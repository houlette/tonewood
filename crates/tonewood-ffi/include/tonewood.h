/*
 * The C ABI of the Tonewood engine. See crates/tonewood-ffi/src/lib.rs for the
 * threading rules.
 *
 * Generated: do not edit. Regenerate with
 *   TONEWOOD_WRITE_HEADER=1 cargo test -p tonewood-ffi --test c_abi
 */


#ifndef TONEWOOD_H
#define TONEWOOD_H

#include <stdint.h>

// UID of the simulated device. It records nothing real.
#define TONEWOOD_SIMULATED_UID "tonewood-simulated"

// See tonewood_open_device.
#define TONEWOOD_PAIR_PREFIX "tonewood-pair:"

// Changes whenever a struct, constant or function here changes incompatibly.
#define TONEWOOD_ABI_VERSION 7

// Channels a status reports meters for; also the most a device can use.
#define TONEWOOD_MAX_CHANNELS 64

// Array sizes of the strings written to the caller, terminator included.
#define TONEWOOD_UID_LEN 256

#define TONEWOOD_NAME_LEN 128

#define TONEWOOD_TEXT_LEN 256

// Longest count-in, in beats.
#define TONEWOOD_COUNT_IN_MAX 32

// Longest strings accepted from the caller, in bytes without the terminator.
#define TONEWOOD_UID_MAX 255

#define TONEWOOD_NAME_MAX 127

#define TONEWOOD_PATH_MAX 1023

// `tonewood_set_section_cues`: sections begin unannounced, as at first.
#define TONEWOOD_CUES_OFF 0

// A chime on each beat of the bar before a section.
#define TONEWOOD_CUES_CHIME 1

// The section's name, then a count, with a chime for what has no word yet.
#define TONEWOOD_CUES_SPOKEN 2

// Longest word that is taken, in frames.
#define TONEWOOD_CUE_WORD_MAX 960000

// `tonewood_bridge_create` flag: list and allow the simulated device.
#define TONEWOOD_CREATE_SIMULATED 1

// `tonewood_bridge_create` flag: the simulated device's inputs carry its
// outputs of the block before, instead of silence.
#define TONEWOOD_CREATE_SIMULATED_LOOPBACK 2

// Function return codes.
#define TONEWOOD_OK 0

// A pointer argument was null.
#define TONEWOOD_ERR_NULL -1

// The list changed since the generation was read; take a new snapshot.
#define TONEWOOD_ERR_STALE -2

// The index is past the end of the list.
#define TONEWOOD_ERR_RANGE -3

// Nothing consistent could be read this time; keep the last value.
#define TONEWOOD_ERR_BUSY -4

// A bug was caught at the boundary.
#define TONEWOOD_ERR_INTERNAL -5

// `TonewoodEvent.kind`: the outcome of the request `request_id`. Every
// accepted request gets exactly one.
#define TONEWOOD_EVENT_RESULT 1

// A take file was finalized: `value0` frames starting at transport frame
// `value1`, `text` its path.
#define TONEWOOD_EVENT_TAKE_FINISHED 2

// Writing a take failed (`code`, `text`). What reached the disk is kept.
#define TONEWOOD_EVENT_TAKE_ERROR 3

// The session stopped for good; `value0` is the fault code. Close or open.
#define TONEWOOD_EVENT_FAULT 4

// The device list was rebuilt.
#define TONEWOOD_EVENT_DEVICES_CHANGED 5

// A MIDI source (`value0`) connected (`value1` = 1) or disconnected (0).
#define TONEWOOD_EVENT_MIDI_CHANGED 6

// The bridge itself stopped. Nothing further will be answered.
#define TONEWOOD_EVENT_BRIDGE_FAILED 7

// The song given to `tonewood_set_song` was made ready for the open device,
// taken in again after an edit, or found to have audio that cannot be played.
// `code` is OK if it plays: then `value0` recordings are silent, `value1` of
// them because their files are missing, `value2` sample libraries cannot be
// played, and `text` says which. Else `code` and
// `text` say why none of it plays, or why an edit is not heard.
#define TONEWOOD_EVENT_SONG 8

// A button, knob or slider of a MIDI keyboard was moved to `value1`, 0 to 127:
// controller number `value0 % 256` on channel `value0 / 256`, counted from 0.
// `text` is what the system calls the keyboard. Of a knob that moves fast only
// the latest value may be told; a press and its release always are.
#define TONEWOOD_EVENT_CONTROL 9

// `TonewoodEvent.code`.
#define TONEWOOD_CODE_OK 0

#define TONEWOOD_CODE_NOT_OPEN 1

#define TONEWOOD_CODE_ALREADY_OPEN 2

#define TONEWOOD_CODE_NO_SUCH_DEVICE 3

#define TONEWOOD_CODE_NO_OUTPUTS 4

#define TONEWOOD_CODE_UNSUPPORTED_RATE 5

#define TONEWOOD_CODE_UNSUPPORTED_FORMAT 6

#define TONEWOOD_CODE_TIMEOUT 7

#define TONEWOOD_CODE_DEVICE_ERROR 8

// Audio hardware needs macOS.
#define TONEWOOD_CODE_UNSUPPORTED 9

#define TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE 10

// Try again: a queue was full, or a punch-in is already waiting.
#define TONEWOOD_CODE_BUSY 11

#define TONEWOOD_CODE_FAULTED 12

#define TONEWOOD_CODE_NO_CAPTURE_INPUTS 13

#define TONEWOOD_CODE_NOT_ARMED 14

#define TONEWOOD_CODE_ALREADY_ARMED 15

#define TONEWOOD_CODE_NOT_APPLIED 16

// A microphone is armed and the speakers are not fully muted.
#define TONEWOOD_CODE_NOT_MUTED 17

#define TONEWOOD_CODE_RECORDING 18

#define TONEWOOD_CODE_REFUSED 19

#define TONEWOOD_CODE_FILE_ERROR 20

// The take file already exists; it is never overwritten.
#define TONEWOOD_CODE_FILE_EXISTS 21

#define TONEWOOD_CODE_MONITOR_ERROR 22

// A punch-in was cancelled by punch-out, disarm or close.
#define TONEWOOD_CODE_CANCELLED 23

#define TONEWOOD_CODE_ALIAS_FILE 24

#define TONEWOOD_CODE_SESSION_ERROR 25

#define TONEWOOD_CODE_INTERNAL 26

// The open device's kinds or roles were relabelled since it was opened. Close
// and reopen it.
#define TONEWOOD_CODE_ALIASES_PENDING 27

// Saving would replace a file this bridge has not loaded. Load it first.
#define TONEWOOD_CODE_ALIAS_NOT_LOADED 28

// The song has recordings at a sample rate that is not supported.
#define TONEWOOD_CODE_SONG_RATE 29

// The song cannot be played for another reason.
#define TONEWOOD_CODE_SONG_ERROR 30

// Nothing was heard on the capture inputs in the last two minutes.
#define TONEWOOD_CODE_NOTHING_PLAYED 31

// `TonewoodEvent.value2` for something played while the transport stood still.
#define TONEWOOD_NO_POSITION UINT64_MAX

// `TonewoodStatus.state`.
#define TONEWOOD_STATE_CLOSED 0

#define TONEWOOD_STATE_OPENING 1

#define TONEWOOD_STATE_OPEN 2

#define TONEWOOD_STATE_CLOSING 3

#define TONEWOOD_STATE_FAULTED 4

#define TONEWOOD_STATE_BRIDGE_FAILED 5

// `TonewoodStatus.fault`.
#define TONEWOOD_FAULT_NONE 0

#define TONEWOOD_FAULT_DEVICE_REMOVED 1

#define TONEWOOD_FAULT_SAMPLE_RATE_CHANGED 2

#define TONEWOOD_FAULT_BUFFER_SIZE_CHANGED 3

#define TONEWOOD_FAULT_STREAM_CONFIG_CHANGED 4

#define TONEWOOD_FAULT_FORMAT_CHANGED 5

#define TONEWOOD_FAULT_SLEPT 6

#define TONEWOOD_FAULT_IO_STOPPED 7

#define TONEWOOD_FAULT_STALLED 8

#define TONEWOOD_FAULT_CALLBACK_PANICKED 9

// `TonewoodStatus.latch_reason`: why the speakers are (not) muted.
#define TONEWOOD_LATCH_NO_CONFIGURATION 0

#define TONEWOOD_LATCH_MIC_ARMED 1

#define TONEWOOD_LATCH_UNKNOWN_INPUT_ARMED 2

#define TONEWOOD_LATCH_RELEASE_HOLD 3

#define TONEWOOD_LATCH_FADING_IN 4

#define TONEWOOD_LATCH_OPEN 5

// Input kinds. Unknown is treated like a microphone.
#define TONEWOOD_INPUT_MIC 0

#define TONEWOOD_INPUT_INSTRUMENT 1

#define TONEWOOD_INPUT_LINE 2

#define TONEWOOD_INPUT_DIGITAL 3

#define TONEWOOD_INPUT_UNKNOWN 4

// Output roles. Only Headphones is left alone by the safety latch.
#define TONEWOOD_OUTPUT_MAINS 0

#define TONEWOOD_OUTPUT_HEADPHONES 1

#define TONEWOOD_OUTPUT_OTHER 2

#define TONEWOOD_OUTPUT_UNKNOWN 3

#define TONEWOOD_MONITOR_SOFTWARE 0

#define TONEWOOD_MONITOR_HARDWARE_DIRECT 1

// `TonewoodDevice.sample_rates` bits.
#define TONEWOOD_RATE_44100 1

#define TONEWOOD_RATE_48000 2

#define TONEWOOD_RATE_88200 4

#define TONEWOOD_RATE_96000 8

// `TonewoodAlias.direction`.
#define TONEWOOD_ALIAS_INPUT 0

#define TONEWOOD_ALIAS_OUTPUT 1

// Array size of `TonewoodSongResult.text` and `TonewoodSaveStatus.text`.
#define TONEWOOD_SONG_TEXT_LEN 2048

// `TonewoodSongResult.code`.
#define TONEWOOD_SONG_OK 0

// The file system refused; `text` says what was being done and why it failed.
#define TONEWOOD_SONG_IO 1

// Not a song, or one that could lead outside its own folder.
#define TONEWOOD_SONG_NOT_A_SONG 2

// Saved by a newer Tonewood; it was not changed.
#define TONEWOOD_SONG_NEWER 3

// `project.json` cannot be read; it was not changed.
#define TONEWOOD_SONG_DAMAGED 4

// Something else has the song open.
#define TONEWOOD_SONG_IN_USE 5

// The edit or name was refused and nothing changed.
#define TONEWOOD_SONG_REFUSED 6

// The disk is failing, so edits are refused until `tonewood_song_save`
// succeeds.
#define TONEWOOD_SONG_NOT_SAVED 7

// The undo history did not fit the song and was dropped; the song is
// unchanged.
#define TONEWOOD_SONG_HISTORY_LOST 8

// The disk has not answered yet.
#define TONEWOOD_SONG_TIMEOUT 9

// A null or malformed argument.
#define TONEWOOD_SONG_BAD_ARGUMENT 10

// A bug was caught at the boundary.
#define TONEWOOD_SONG_INTERNAL 11

// There was nothing to undo or redo.
#define TONEWOOD_SONG_NOTHING 12

// The recording's file is not in the song.
#define TONEWOOD_SONG_AUDIO_MISSING 13

// The recording's file is damaged, too short or not the one that was
// recorded; `text` says which.
#define TONEWOOD_SONG_AUDIO_UNUSABLE 14

// Frames a second in what `tonewood_song_layout` and `tonewood_song_grid`
// return.
#define TONEWOOD_LAYOUT_RATE 48000

// `TonewoodSaveStatus.state`.
#define TONEWOOD_SAVE_SAVED 0

#define TONEWOOD_SAVE_SAVING 1

#define TONEWOOD_SAVE_FAILED 2

// One engine and its control thread. Every method may be called from any
// thread; dropping it stops audio, finalizes a take and joins the thread.
typedef struct TonewoodBridge TonewoodBridge;

// An open song file, locked against other writers until it is closed.
typedef struct TonewoodSong TonewoodSong;

// The engine's state, copied out whole. The meters are the exception: each is
// the peak since the previous `tonewood_status` call, whoever made it.
typedef struct TonewoodStatus {
  // Counts publications; unchanged means nothing new.
  uint64_t sequence;
  // Transport frame at the start of the last audio block...
  uint64_t transport_frame;
  // ...and when that block's input was captured, on the clock of
  // `tonewood_host_time_ns`. While playing and not waiting, the frame at time `t` is
  // `transport_frame + (t - transport_host_ns) * sample_rate_hz / 1e9`,
  // heard later by the output latency.
  uint64_t transport_host_ns;
  uint64_t callbacks;
  // Recorded frames lost since the session opened.
  uint64_t capture_dropped_frames;
  // Events lost because the app did not poll, since the bridge was created.
  uint64_t events_dropped;
  // MIDI events received since the session opened, and those lost.
  uint64_t midi_events;
  uint64_t midi_dropped;
  // Frames of the song that were silent because the disk was late, summed
  // over what plays at once, since the song was made ready.
  uint64_t song_missed_frames;
  // Current generation of the device, MIDI and alias lists.
  uint64_t snapshot_generation;
  uint32_t state;
  uint32_t fault;
  uint32_t sample_rate_hz;
  uint32_t buffer_frames;
  uint32_t input_channels;
  uint32_t output_channels;
  // Audio dropouts reported by the device.
  uint32_t overloads;
  uint32_t latch_reason;
  // How many frames late a take is against what was heard while it was
  // played, as the device reports it. `tonewood_song_add_take` wants it.
  uint32_t latency_frames;
  // Beats left before a take starts, the one being counted included; 0
  // when none is counted in.
  uint32_t count_in;
  // Each 0 or 1.
  uint8_t playing;
  uint8_t recording;
  uint8_t armed;
  uint8_t latch_engaged;
  // Every output that is not headphones is at exactly zero.
  uint8_t fully_muted;
  // A mic is armed under hardware direct monitoring, which software cannot
  // mute. Warn the user.
  uint8_t hardware_direct_mic_risk;
  // The open device is the simulated one.
  uint8_t simulated;
  uint8_t punch_in_pending;
  // The labels give a channel of the open device another kind or role than
  // the one in force, which lasts until the next open. Software monitoring
  // was switched off when this began; arm, punch-in and turning it on are
  // refused meanwhile. Names don't count.
  uint8_t aliases_pending;
  // Told to play, but the song is still being read: the transport stands
  // still until it is ready.
  uint8_t waiting;
  uint8_t reserved[6];
  float input_peak[TONEWOOD_MAX_CHANNELS];
  float output_peak[TONEWOOD_MAX_CHANNELS];
} TonewoodStatus;

typedef struct TonewoodEvent {
  // The request this answers; 0 if it answers none.
  uint64_t request_id;
  uint64_t value0;
  uint64_t value1;
  // Only used by `tonewood_keep_played` and `TONEWOOD_EVENT_SONG`.
  uint64_t value2;
  uint32_t kind;
  int32_t code;
  // UTF-8, NUL-terminated.
  char text[TONEWOOD_TEXT_LEN];
} TonewoodEvent;

// Sizes of the lists at one generation.
typedef struct TonewoodSnapshot {
  uint64_t generation;
  uint32_t device_count;
  uint32_t midi_port_count;
  uint32_t alias_count;
  uint32_t reserved;
} TonewoodSnapshot;

typedef struct TonewoodDevice {
  char uid[TONEWOOD_UID_LEN];
  char name[TONEWOOD_NAME_LEN];
  uint32_t input_channels;
  uint32_t output_channels;
  // `TONEWOOD_RATE_*` bits.
  uint32_t sample_rates;
  uint32_t min_buffer_frames;
  uint32_t max_buffer_frames;
  uint32_t sample_rate_hz;
  uint32_t buffer_frames;
  // Not real hardware: nothing recorded from it is a performance.
  uint32_t simulated;
} TonewoodDevice;

typedef struct TonewoodMidiPort {
  // The system's permanent identifier of the source.
  int32_t source_id;
  // Port slot while a session is open, else -1.
  int32_t port;
  uint32_t connected;
  char name[TONEWOOD_NAME_LEN];
} TonewoodMidiPort;

// A user's label for one channel of one device.
typedef struct TonewoodAlias {
  char device_uid[TONEWOOD_UID_LEN];
  char name[TONEWOOD_NAME_LEN];
  uint32_t direction;
  // 0-based.
  uint32_t channel;
  // `TONEWOOD_INPUT_*` or `TONEWOOD_OUTPUT_*` by direction.
  uint32_t kind_or_role;
} TonewoodAlias;

// What became of a call on a song.
typedef struct TonewoodSongResult {
  int32_t code;
  // UTF-8, NUL-terminated; empty on success.
  char text[TONEWOOD_SONG_TEXT_LEN];
} TonewoodSongResult;

// Whether the song in memory is the song on disk.
typedef struct TonewoodSaveStatus {
  // Edits not on disk yet.
  uint64_t unsaved;
  // `TONEWOOD_SAVE_*`.
  uint32_t state;
  uint32_t reserved;
  // Why saving failed.
  char text[TONEWOOD_SONG_TEXT_LEN];
} TonewoodSaveStatus;

// A moment of a song as musicians count it.
typedef struct TonewoodPlace {
  // How much of the bar has gone by, from 0 up to 1.
  double bar_part;
  // The first bar is 1; bars before the song count down from 0.
  int64_t bar;
  // From 1. It turns on the sample its click starts at.
  uint32_t beat;
  // Beats in this bar.
  uint32_t beats;
} TonewoodPlace;

#ifdef __cplusplus
extern "C" {
#endif // __cplusplus

uint32_t tonewood_abi_version(void);

// The clock of `TonewoodStatus.transport_host_ns`.
uint64_t tonewood_host_time_ns(void);

// `flags` is zero or `TONEWOOD_CREATE_*` bits. Returns null for unknown bits
// or if no thread could be started. Device enumeration happens afterwards;
// wait for `TONEWOOD_EVENT_DEVICES_CHANGED`.
struct TonewoodBridge *tonewood_bridge_create(uint32_t flags);

// Stops audio, finalizes a take being recorded and joins the control thread.
// Waits for a device that is still opening.
//
// # Safety
// `bridge` must be null or from `tonewood_bridge_create`, not destroyed
// before, with no other call on it running or to come.
int32_t tonewood_bridge_destroy(struct TonewoodBridge *bridge);

// Opens a device. `capture_inputs` are the 0-based input channels a take
// records, in file order; null is allowed if `capture_count` is 0. If the
// device lacks any of them, it opens all the same, but `tonewood_arm` answers
// `TONEWOOD_CODE_CHANNEL_OUT_OF_RANGE` and nothing is kept to be saved later.
//
// `uid` may also be `TONEWOOD_PAIR_PREFIX`, the UID of a device with outputs
// only, a line feed and the UID of a mic: the two are then used as one device,
// as a headset needs whose mic is a device of its own.
//
// # Safety
// `bridge` must be null or live, `uid` null or a C string, and
// `capture_inputs` readable for `capture_count` elements.
uint64_t tonewood_open_device(const struct TonewoodBridge *bridge,
                              const char *uid,
                              uint32_t sample_rate_hz,
                              uint32_t buffer_frames,
                              const uint32_t *capture_inputs,
                              uint32_t capture_count);

// Stops audio, finalizing a take being recorded.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_close_device(const struct TonewoodBridge *bridge);

// Starts the transport.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_play(const struct TonewoodBridge *bridge);

// Stops the transport.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_stop(const struct TonewoodBridge *bridge);

// Moves the transport to `frame`.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_locate(const struct TonewoodBridge *bridge, uint64_t frame);

// The click's tempo while no song is set; refused unless finite and positive, then clamped to the
// engine's range.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_bpm(const struct TonewoodBridge *bridge, double bpm);

// How the song's sections are announced, in the headphones only: one of
// `TONEWOOD_CUES_*`. Holds for songs and devices still to come.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_section_cues(const struct TonewoodBridge *bridge, uint32_t cues);

// Hands in how `text` sounds when spoken: a section's name, or "2", "3" and so
// on for the count. `count` mono frames at any rate; silence around the word
// and its loudness do not matter. A later one for the same text replaces it.
// Returns 0 if it is empty or too long.
//
// # Safety
// `bridge` must be null or live, `text` null or a C string, and `samples` null
// or readable for `count` floats.
uint64_t tonewood_add_cue_word(const struct TonewoodBridge *bridge,
                               const char *text,
                               uint32_t sample_rate_hz,
                               const float *samples,
                               uint32_t count);

// Creates the take file at `path`, which must not exist, and record-arms the
// capture inputs.
//
// # Safety
// `bridge` must be null or live and `path` null or a C string.
uint64_t tonewood_arm(const struct TonewoodBridge *bridge, const char *path);

// Starts the armed take. If a microphone is armed, waits up to 2 s for the
// speakers to mute; punch-out, disarm and close cancel the wait.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_punch_in(const struct TonewoodBridge *bridge);

// Starts the transport and the armed take on the same frame, where the
// transport stands. `count_in_beats`, at most `TONEWOOD_COUNT_IN_MAX`, first
// counts that many beats of the click that lead up to there, and moves the
// start back to the bar line; it needs a song to count by
// (`TONEWOOD_CODE_SONG_ERROR`). Refused while the transport runs
// (`TONEWOOD_CODE_NOT_APPLIED`).
//
// Answered when the take has started. Waits for the speakers to mute, as
// `tonewood_punch_in` does, and for a song that is still being read. Stop,
// locate, punch-out, disarm and close call it off, which stops the transport
// and leaves the take armed and empty.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_start_take(const struct TonewoodBridge *bridge, uint32_t count_in_beats);

// As `tonewood_start_take`, to record what is played on MIDI keyboards, or with
// `tonewood_play_midi`, instead of an input: nothing is armed, no speaker is
// muted and there is no file. `tonewood_end_notes` ends it, and answers this
// with `TONEWOOD_CODE_CANCELLED` if it comes before the start.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_start_notes(const struct TonewoodBridge *bridge, uint32_t count_in_beats);

// Ends what `tonewood_start_notes` began, and leaves the transport as it is,
// unless that has yet to start. Answered with what `tonewood_song_add_notes`
// needs: `value1` frames from frame `value0` on, which the transport was at
// frame `value2` for; no frames if it had not started. Keys still down are let
// go. Also works after a fault, or once the device was closed. Answers
// `TONEWOOD_CODE_NOT_ARMED` if nothing was begun.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_end_notes(const struct TonewoodBridge *bridge);

// Ends the take. Answered once its file is finalized, with `value0` frames
// starting at frame `value1`; no frames if it had not started, which leaves it
// armed.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_punch_out(const struct TonewoodBridge *bridge);

// Disarms the capture inputs; refused while recording. An armed take that was
// never punched in has its file removed.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_disarm(const struct TonewoodBridge *bridge);

// Writes the last two minutes of the capture inputs to a new file at `path`
// (without any, there is only what was played on keys, and never a file):
// they are kept from when the device was opened, armed or not, playing or not,
// and so can be had after something was played without recording. Also works
// after a fault, until the device is closed. Nothing is used up by it.
//
// Answered once the file is written, with the part of it that was just played:
// the last stretch with the song or without that holds a few seconds of sound,
// or of keys held down on a MIDI keyboard. `text` is the file's path, or empty
// if there was no sound: then there is no file, only what was played on keys.
// It is `value1` frames from frame `value0` of the file on, and was played with
// the transport at frame `value2`, or `TONEWOOD_NO_POSITION` if that stood
// still. `tonewood_song_add_played` puts it in a song. If nothing was played
// at all, it answers `TONEWOOD_CODE_NOTHING_PLAYED`.
//
// # Safety
// `bridge` must be null or live and `path` null or a C string.
uint64_t tonewood_keep_played(const struct TonewoodBridge *bridge, const char *path);

// Software monitoring of one input channel; `on` is 0 or 1.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_monitored(const struct TonewoodBridge *bridge, uint32_t channel, uint32_t on);

// `mode` is a `TONEWOOD_MONITOR_*` value.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_monitoring_mode(const struct TonewoodBridge *bridge, uint32_t mode);

// Where the click goes. `to_mains` and `to_cue` are 0 or 1; gains are linear.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_click_routing(const struct TonewoodBridge *bridge,
                                    uint32_t to_mains,
                                    uint32_t to_cue,
                                    float mains_gain,
                                    float cue_gain);

// "More Me (-1) <-> More Band (+1)".
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_tilt(const struct TonewoodBridge *bridge, float tilt);

// Headphone-only Comfort Reverb, 0 to 1.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_reverb_level(const struct TonewoodBridge *bridge, float level);

// Rebuilds the device and MIDI port lists.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_refresh_devices(const struct TonewoodBridge *bridge);

// Names a 0-based input channel and says what is plugged in.
//
// A device that is open keeps the kind it was opened with. When the new one
// differs (`TonewoodStatus.aliases_pending`, result `value0` = 1), software
// monitoring of every input is switched off, also during a take, and stays
// off until turned on again, even if the label is changed back. Meanwhile arm,
// punch-in and turning monitoring on answer
// `TONEWOOD_CODE_ALIASES_PENDING`, and a waiting punch-in is cancelled with
// it; a take already recording, punch-out, disarm and stop are unaffected.
// Playback and click keep their routing. Reopen the device, or change the
// label back.
//
// # Safety
// `bridge` must be null or live; `uid` and `name` null or C strings.
uint64_t tonewood_set_input_alias(const struct TonewoodBridge *bridge,
                                  const char *uid,
                                  uint32_t channel,
                                  const char *name,
                                  uint32_t kind);

// Names a 0-based output channel and says where it goes. A new role on an
// open device waits for the next open and switches software monitoring off,
// as for `tonewood_set_input_alias`.
//
// # Safety
// `bridge` must be null or live; `uid` and `name` null or C strings.
uint64_t tonewood_set_output_alias(const struct TonewoodBridge *bridge,
                                   const char *uid,
                                   uint32_t channel,
                                   const char *name,
                                   uint32_t role);

// Replaces the alias table with the file's; a missing file is an empty table.
// Do this before editing: it is what allows saving back to the file. Changed
// kinds or roles of an open device wait, as for `tonewood_set_input_alias`.
//
// # Safety
// `bridge` must be null or live and `path` null or a C string.
uint64_t tonewood_load_aliases(const struct TonewoodBridge *bridge, const char *path);

// Atomically writes the alias table. An existing file is replaced only if it
// is the one this bridge last loaded or saved, compared by canonical path
// (`TONEWOOD_CODE_ALIAS_NOT_LOADED` otherwise). A corrupt or newer file is
// not replaced either.
//
// # Safety
// `bridge` must be null or live and `path` null or a C string.
uint64_t tonewood_save_aliases(const struct TonewoodBridge *bridge, const char *path);

// Copies the current status. Lock-free; meant to be called every frame.
// Returns `TONEWOOD_OK`, or a negative code leaving `out` untouched.
//
// # Safety
// `bridge` must be null or live and `out` null or writable.
int32_t tonewood_status(const struct TonewoodBridge *bridge, struct TonewoodStatus *out);

// Takes the oldest event. Returns 1 if `out` was written, 0 if there is none,
// or a negative code.
//
// # Safety
// `bridge` must be null or live and `out` null or writable.
int32_t tonewood_poll_event(const struct TonewoodBridge *bridge, struct TonewoodEvent *out);

// The current generation of the lists and their sizes.
//
// # Safety
// `bridge` must be null or live and `out` null or writable.
int32_t tonewood_snapshot(const struct TonewoodBridge *bridge, struct TonewoodSnapshot *out);

// Device `index` of the lists at `generation`.
//
// # Safety
// `bridge` must be null or live and `out` null or writable.
int32_t tonewood_device_at(const struct TonewoodBridge *bridge,
                           uint64_t generation,
                           uint32_t index,
                           struct TonewoodDevice *out);

// MIDI port `index` of the lists at `generation`.
//
// # Safety
// `bridge` must be null or live and `out` null or writable.
int32_t tonewood_midi_port_at(const struct TonewoodBridge *bridge,
                              uint64_t generation,
                              uint32_t index,
                              struct TonewoodMidiPort *out);

// Plays `count` bytes of MIDI 1.0 (at most 1024) on the open device, as of now:
// what the app's own keys play. They count as a MIDI keyboard of their own,
// both for `tonewood_set_live_part` and `tonewood_keep_played`, but cause no
// `TONEWOOD_EVENT_CONTROL`. Does not wait for the control thread. Returns
// `TONEWOOD_ERR_RANGE` if no device is open. Keys that are down when the device
// closes are let go.
//
// # Safety
// `bridge` must be null or live, and `bytes` null or readable for `count`.
int32_t tonewood_play_midi(const struct TonewoodBridge *bridge,
                           const uint8_t *bytes,
                           uint32_t count);

// As if the open simulated device's keyboard sent `count` bytes of MIDI 1.0
// (at most 1024). Returns `TONEWOOD_ERR_RANGE` if no such device is open.
//
// # Safety
// `bridge` must be null or live, and `bytes` null or readable for `count`.
int32_t tonewood_simulate_midi(const struct TonewoodBridge *bridge,
                               const uint8_t *bytes,
                               uint32_t count);

// Alias `index` of the lists at `generation`.
//
// # Safety
// `bridge` must be null or live and `out` null or writable.
int32_t tonewood_alias_at(const struct TonewoodBridge *bridge,
                          uint64_t generation,
                          uint32_t index,
                          struct TonewoodAlias *out);

// Where things lie in the active arrangement, as JSON to be freed with
// `tonewood_string_free`; null if there is no song. An object of: `sections`
// in playing order, with `id`, `name`, `first_bar` (the song's first is 1),
// `bars`, `words` (as for `tonewood_song_set_words`) and `phrases`, each with
// `cells`: some `words`, the `chord` over them, and `at`, how many bars into
// the song they come, in parts of a bar; `clips`, those that play, with `id`, `start` and `end` in frames
// at `TONEWOOD_LAYOUT_RATE`, whatever rate the song plays at; `note_clips`
// likewise, with their `part`, their `lane` or null, and `notes`, each a list of its start, its end
// and its key, 60 being middle C; `takes`,
// where each recording was played as a whole, heard there or not, in several
// pieces if its sections were moved apart: `id`, `part`,
// `start`, `end` and `source_offset_frames`, its frame at `start`; and
// `lanes`, each with its `id` and `pan`, where its voice or the user put it
// within its part. Does not wait for the disk.
//
// # Safety
// `song` must be null or an open song.
char *tonewood_song_layout(const struct TonewoodSong *song);

// The frame, at `TONEWOOD_LAYOUT_RATE`, of each of `count` points from the
// start of `first_bar` (1 or later), `per_bar` of them evenly spaced in each
// bar. Between two of them time goes by evenly, near enough to draw. Does not
// wait for the disk.
//
// # Safety
// `song` must be null or an open song, `frames` null or writable for `count`
// elements.
int32_t tonewood_song_grid(const struct TonewoodSong *song,
                           int64_t first_bar,
                           uint32_t per_bar,
                           int64_t *frames,
                           uint32_t count);

// The lowest and the highest sample (0 if all are above or below it), one after
// the other, in each of `count` runs of `frames_per_peak` frames of the
// recording `take`, from its frame `first_frame` on. Zeros past its end. Waits for the disk, but not for other
// calls on the song: read a long recording piece by piece, off the main
// thread. `TONEWOOD_SONG_AUDIO_MISSING` or `TONEWOOD_SONG_AUDIO_UNUSABLE` if
// the recording cannot be played either.
//
// # Safety
// `song` must be null or an open song, `peaks` null or writable for twice
// `count` elements, `result` null or writable.
void tonewood_song_waveform(const struct TonewoodSong *song,
                            uint64_t take,
                            uint64_t first_frame,
                            uint32_t frames_per_peak,
                            float *peaks,
                            uint32_t count,
                            struct TonewoodSongResult *result);

// Creates the song file `path`, which must not exist and ends in `.songproj`,
// and opens it. Waits for the disk, like every call here said to; make those
// off the main thread. Returns null and says why in `result` if it cannot.
//
// # Safety
// `path` and `title` must be null or C strings, `result` null or writable.
struct TonewoodSong *tonewood_song_create(const char *path,
                                          const char *title,
                                          struct TonewoodSongResult *result);

// Opens a song file, bringing back edits a crash left unfinished. Waits for
// the disk. Returns null and says why in `result` if it cannot.
//
// The functions on a song may be called from any thread, except
// `tonewood_song_close`, which must be the last. Edits are saved by
// themselves, soon after they are made.
//
// # Safety
// `path` must be null or a C string, `result` null or writable.
struct TonewoodSong *tonewood_song_open(const char *path, struct TonewoodSongResult *result);

// Closes a song. Waits for the disk to finish what it can; call
// `tonewood_song_save` first to know whether everything was saved.
//
// # Safety
// `song` must be null or an open song, with no other call on it running or to
// come.
void tonewood_song_close(struct TonewoodSong *song);

// Writes the whole song and waits for the disk. Edits save themselves, so
// this is for closing a song and for trying again after saving failed.
//
// # Safety
// `song` must be null or an open song, `result` null or writable.
void tonewood_song_save(const struct TonewoodSong *song, struct TonewoodSongResult *result);

// Whether every edit is on disk. Returns `TONEWOOD_ERR_BUSY` while
// `tonewood_song_save` runs.
//
// # Safety
// `song` must be null or an open song, `out` null or writable.
int32_t tonewood_song_save_status(const struct TonewoodSong *song, struct TonewoodSaveStatus *out);

// The song as JSON, to be freed with `tonewood_string_free`; null if there is
// no song. An object of: `song`, as in `project.json`; `next_id`, which the
// next thing added to the song will have as its id; `undo` and `redo`, the
// names of the steps they would take, or null; and what opening found:
// `recovered_edits`, `problems` and `missing_audio`.
//
// # Safety
// `song` must be null or an open song.
char *tonewood_song_json(const struct TonewoodSong *song);

// Frees a string returned by `tonewood_song_json` or
// `tonewood_song_take_path`.
//
// # Safety
// `text` must be null or such a string, not freed before.
void tonewood_string_free(char *text);

// Makes the edits in the JSON array `ops`, all or none, as one undo step
// called `label`. They are the operations of `Op` in
// `crates/tonewood-project/src/ops.rs`, such as
// `[{"set_title":"River"},{"set_tempo":{"milli_bpm":92000}}]`. Does not wait
// for the disk.
//
// # Safety
// `song` must be null or an open song, `label` and `ops` null or C strings,
// and `result` null or writable.
void tonewood_song_edit(const struct TonewoodSong *song,
                        const char *label,
                        const char *ops,
                        struct TonewoodSongResult *result);

// As `tonewood_song_edit`, for edits that change which sections follow one
// another in the active arrangement, how long they are, or which arrangement is
// active. Recordings that cross from one section into another that will no
// longer follow it are cut there, so that each section keeps its own bars.
//
// # Safety
// As for `tonewood_song_edit`.
void tonewood_song_arrange(const struct TonewoodSong *song,
                           const char *label,
                           const char *ops,
                           struct TonewoodSongResult *result);

// Replaces the words and chords of a section by `text`, as one undo step
// called `label`. Each line is a phrase, with each chord in brackets before the
// word it changes on: "[G]We left the [Em7]porchlight". A line shares the bars
// of the section with the others, or says with `|` where its bars begin.
// Chords are those that are fingered with the song's capo. Does not wait for
// the disk.
//
// # Safety
// `song` must be null or an open song, `label` and `text` null or C strings,
// and `result` null or writable.
void tonewood_song_set_words(const struct TonewoodSong *song,
                             const char *label,
                             uint64_t section,
                             const char *text,
                             struct TonewoodSongResult *result);

// Shapes recordings on the timeline, as one undo step called `label`: `clips`
// of them, by their ids, which are one to the eye, such as two mics. `shape`
// is JSON, with frames of the song at `TONEWOOD_LAYOUT_RATE`: one of
// `{"move":{"from":0,"to":48000}}` (in musical time), `{"start":0}` and
// `{"end":0}` (heard from there or up to there), `{"fade_in":0}` and
// `{"fade_out":0}` (how long), `{"gain":-300}` (hundredths of a dB, of the
// first; the others change as much), `{"split":0}`, or `"remove"`. What a
// recording newly covers gives way. With a `gesture`, not null, as
// `tonewood_song_drag`. Does not wait for the disk.
//
// # Safety
// `song` must be null or an open song, `gesture`, `label` and `shape` null or
// C strings, `clips` null or readable for `count` elements, and `result` null
// or writable.
void tonewood_song_shape(const struct TonewoodSong *song,
                         const char *gesture,
                         const char *label,
                         const uint64_t *clips,
                         uint32_t count,
                         const char *shape,
                         struct TonewoodSongResult *result);

// As `tonewood_song_edit`, for a control being dragged: calls in a row with
// the same `gesture`, a name for the control, make one undo step, until
// `tonewood_song_end_drag` or any other edit, undo or redo.
//
// # Safety
// As `tonewood_song_edit`; `gesture` must be null or a C string.
void tonewood_song_drag(const struct TonewoodSong *song,
                        const char *gesture,
                        const char *label,
                        const char *ops,
                        struct TonewoodSongResult *result);

// The control was let go: the next drag is an undo step of its own.
//
// # Safety
// `song` must be null or an open song.
void tonewood_song_end_drag(const struct TonewoodSong *song);

// Takes back the latest step, or with `redo` = 1 makes the last one taken back
// again. `TONEWOOD_SONG_NOTHING` if there is none.
//
// # Safety
// `song` must be null or an open song, `result` null or writable.
void tonewood_song_undo(const struct TonewoodSong *song,
                        uint32_t redo,
                        struct TonewoodSongResult *result);

// A new file in the song's folder to record a take called `name` into, to be
// freed with `tonewood_string_free`. Recording there means that nothing has to
// be moved afterwards, and that a crash leaves the take with its song. Null if
// there is no room for one; `result` says why.
//
// # Safety
// `song` must be null or an open song, `name` null or a C string, `result`
// null or writable.
char *tonewood_song_take_path(const struct TonewoodSong *song,
                              const char *name,
                              struct TonewoodSongResult *result);

// Puts the finished take at `path` into the song as `name`, on part `part`,
// where it was played, as one undo step called `label`. `latency_frames` is
// `TonewoodStatus.latency_frames` of the device it was recorded on: the take
// is moved earlier by that much, so that it lies with what was heard. Undo
// takes it out of the song and leaves the file. Waits for the disk.
//
// # Safety
// `song` must be null or an open song, `path`, `name` and `label` null or C
// strings, and `result` null or writable.
void tonewood_song_add_take(const struct TonewoodSong *song,
                            const char *path,
                            uint64_t part,
                            const char *name,
                            const char *label,
                            uint32_t latency_frames,
                            struct TonewoodSongResult *result);

// Adds what `tonewood_keep_played` of `bridge` kept last, in one undo step: as
// `tonewood_song_add_take` its file, of which only `frames` from `first_frame`
// on are to be heard, at transport frame `at_frame`; and what was played on a
// keyboard then, as notes of `keys_part`, which gets an electric piano if it
// has no instrument. `path` is null if there is no file, and with a null
// `bridge` no notes are added. For something played along with the song, add
// `TonewoodStatus.latency_frames` to `first_frame`. The rest stays in the file.
//
// # Safety
// As for `tonewood_song_add_take`, and `bridge` must be null or live.
void tonewood_song_add_played(const struct TonewoodSong *song,
                              const struct TonewoodBridge *bridge,
                              const char *path,
                              uint64_t part,
                              uint64_t keys_part,
                              const char *name,
                              const char *label,
                              uint64_t at_frame,
                              uint64_t first_frame,
                              uint64_t frames,
                              struct TonewoodSongResult *result);

// Puts what was played on keys between `tonewood_start_notes` and
// `tonewood_end_notes` of `bridge` on `part`, as one undo step called `label`.
// The three numbers `tonewood_end_notes` answered are `first_frame`, `frames`
// and `at_frame`; `latency_frames` is `TonewoodStatus.latency_frames`. Only
// what was played from transport frame `from_frame` up to `to_frame` counts,
// or to its end if that is sooner, and it takes the place of the notes that
// the part, without its lanes, has there. A key struck up to a 32nd note early
// counts as on time. The part gets an electric piano if it has no instrument.
// Refused, and nothing changes, if no key was played there. Waits for the
// disk.
//
// # Safety
// `song` must be null or an open song, `bridge` null or live, `label` null or a
// C string, and `result` null or writable.
void tonewood_song_add_notes(const struct TonewoodSong *song,
                             const struct TonewoodBridge *bridge,
                             uint64_t part,
                             const char *label,
                             uint32_t latency_frames,
                             uint64_t at_frame,
                             uint64_t first_frame,
                             uint64_t frames,
                             uint64_t from_frame,
                             uint64_t to_frame,
                             struct TonewoodSongResult *result);

// As `tonewood_song_add_take`, for a take that was only meant for the stretch
// from transport frame `from_frame` up to `to_frame` and was played along to
// before and after it. What the part had there gives way, with a crossfade on
// each side; the rest of the take stays in the song, to be chosen later with
// `tonewood_song_choose_take`. Refused if the take ends before the stretch.
//
// # Safety
// As for `tonewood_song_add_take`.
void tonewood_song_add_punched(const struct TonewoodSong *song,
                               const char *path,
                               uint64_t part,
                               const char *name,
                               const char *label,
                               uint32_t latency_frames,
                               uint64_t from_frame,
                               uint64_t to_frame,
                               struct TonewoodSongResult *result);

// As `tonewood_song_add_punched`, for a take that was recorded while the
// stretch was repeated, with `tonewood_set_song_looped`: every pass becomes a
// recording of its own, the first called `name` and the others after it, and
// the last whole one is heard. One that was broken off in its first half is
// left out, unless it is the only one. One undo step.
//
// # Safety
// As for `tonewood_song_add_take`.
void tonewood_song_add_looped(const struct TonewoodSong *song,
                              const char *path,
                              uint64_t part,
                              const char *name,
                              const char *label,
                              uint32_t latency_frames,
                              uint64_t from_frame,
                              uint64_t to_frame,
                              struct TonewoodSongResult *result);

// Has the recording `take` heard from frame `from_frame` up to `to_frame` of
// the song, counted at the recording's own sample rate, in place of what its
// part has there, as one undo step called `label`. As far as the recording
// reaches; refused if it has nothing there, or if it is not known where it was
// played. Does not wait for the disk.
//
// # Safety
// `song` must be null or an open song, `label` null or a C string, `result`
// null or writable.
void tonewood_song_choose_take(const struct TonewoodSong *song,
                               const char *label,
                               uint64_t take,
                               uint64_t from_frame,
                               uint64_t to_frame,
                               struct TonewoodSongResult *result);

// Where transport frame `frame` lies in the active arrangement. Never waits
// for the disk; meant to be called every frame.
//
// # Safety
// `song` must be null or an open song, `out` null or writable.
int32_t tonewood_song_place(const struct TonewoodSong *song,
                            uint32_t sample_rate_hz,
                            double frame,
                            struct TonewoodPlace *out);

// How much the EQ of `part`, a band part or a lane of one, turns each of
// `count` pitches up or down, in dB. They go from `low_hz` to `high_hz`, both
// from 10 to 20000, in equal musical steps. For drawing: bands that react to
// the level are shown at rest. Does not wait for the disk.
//
// # Safety
// `song` must be null or an open song, `db` null or writable for `count`
// elements.
int32_t tonewood_song_eq_curve(const struct TonewoodSong *song,
                               uint64_t part,
                               double low_hz,
                               double high_hz,
                               float *db,
                               uint32_t count);

// How many beats each of `count` bars from `first_bar` (1 or later) has.
//
// # Safety
// `song` must be null or an open song, `beats` null or writable for `count`
// elements.
int32_t tonewood_song_bars(const struct TonewoodSong *song,
                           int64_t first_bar,
                           uint32_t *beats,
                           uint32_t count);

// Plays the recordings of `song` as it is now, and makes the click follow its
// tempo and time signatures, on the open device and any opened later. Null
// plays none, with the click at `tonewood_set_bpm`'s steady tempo. Call it
// again after each edit, which is then heard without stopping.
//
// The result only answers for the click. The recordings are read meanwhile,
// and a `TONEWOOD_EVENT_SONG` tells what became of them each time; playing
// waits for a song that is read for the first time. A song may be closed while
// it plays, but its folder must stay where it is.
//
// # Safety
// `bridge` must be null or live, `song` null or an open song.
uint64_t tonewood_set_song(const struct TonewoodBridge *bridge, const struct TonewoodSong *song);

// Has every MIDI keyboard play the instrument of `part` as it is played, in the
// song given with `tonewood_set_song`, on the open device and any opened later.
// It is heard stopped and along with the song, through the part's effects,
// level and room, and follows each edit given with `tonewood_set_song`.
//
// Keys that are down when the part changes are let go. A part without an
// instrument is silent, or with a nonzero `or_piano` an electric piano. If only
// its lanes have instruments, the first of those plays. 0, or a part that the
// song does not have, plays nothing. Drum pads, on MIDI channel 10, are not
// heard.
//
// # Safety
// `bridge` must be null or live.
uint64_t tonewood_set_live_part(const struct TonewoodBridge *bridge,
                                uint64_t part,
                                uint32_t or_piano);

// As `tonewood_set_song`, but with nothing of `part`'s own recordings from
// transport frame `from_frame` up to `to_frame`, at `sample_rate_hz`: what to
// play along with while that is recorded anew. The song itself does not
// change; give it again with `tonewood_set_song` afterwards. Returns 0 if
// there is no such part or rate.
//
// # Safety
// `bridge` must be null or live, `song` null or an open song.
uint64_t tonewood_set_song_without(const struct TonewoodBridge *bridge,
                                   const struct TonewoodSong *song,
                                   uint64_t part,
                                   uint32_t sample_rate_hz,
                                   uint64_t from_frame,
                                   uint64_t to_frame);

// As `tonewood_set_song_without`, but without `part`'s own notes there instead
// of its recordings: for `tonewood_start_notes`. `to_frame` may be past the end
// of the song.
//
// # Safety
// As for `tonewood_set_song_without`.
uint64_t tonewood_set_song_without_notes(const struct TonewoodBridge *bridge,
                                         const struct TonewoodSong *song,
                                         uint64_t part,
                                         uint32_t sample_rate_hz,
                                         uint64_t from_frame,
                                         uint64_t to_frame);

// As `tonewood_set_song_without`, and with those frames repeated without a gap
// once they are reached. The transport position goes on counting: at `to_frame`
// and past it, it is the song at `from_frame` that is heard, then on from
// there, again and again. A take is one file over all the passes, to be added
// with `tonewood_song_add_looped`. Give it while stopped. Returns 0 if the
// stretch is empty, too.
//
// # Safety
// `bridge` must be null or live, `song` null or an open song.
uint64_t tonewood_set_song_looped(const struct TonewoodBridge *bridge,
                                  const struct TonewoodSong *song,
                                  uint64_t part,
                                  uint32_t sample_rate_hz,
                                  uint64_t from_frame,
                                  uint64_t to_frame);

#ifdef __cplusplus
}  // extern "C"
#endif  // __cplusplus

#endif  /* TONEWOOD_H */
