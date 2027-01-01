# Tonewood

**A musician-first native macOS Digital Audio Workstation (DAW)** for solo folk-rock and Americana production—built to capture multi-part vocal harmonies, layered acoustic and electric guitars, live V-Drums, piano, Wurlitzer, and Hammond B3 organ without spreadsheet track sprawl or 1970s patchbay routing.

> **Status (2026-12-30):** The sound engine is well ahead of the app.
>
> - **Engine:** recording, monitoring, streaming, tempo, the song file, song playback, the studio effects, three instruments, a sampler, the master chain and export are built, and tested automatically without audio hardware. Not all of it can be used in a song yet; each section below says what is missing.
> - **macOS app:** opens, saves and edits songs, plays their recordings and shows them on a timeline, and records takes into them. You can record over chosen bars, choose between takes, move and trim recordings, and mute, solo, and set the level, tone and place on the stage of each part. It can't change a mix from section to section, measure loudness or export yet.
> - **Not tested:** nothing has run on an audio interface or MIDI device yet (`#4`), and nobody has judged the sound by ear.

---

## Core Design Principles

### 6 Musical Band Parts Instead of a 36-Row Spreadsheet
Songs stay organized around expandable **Band Part Containers** rather than dozens of thin engineering channels:
- **Vocals** (Lead, Double L/R, High/Mid/Low Harmonies, plus `Tighten Consonants & Releases 0–100%`)
- **Acoustic Guitars** (Unified multi-mic `Neck <-> Body` blend, tuning/capo/mic header badges)
- **Electric Guitars** (Unified `DI <-> Amp` blend, hardware re-amp loop support)
- **Keys / Organ** (Yamaha P-60 external instrument, modeled B3 + Rotary Leslie, Wurlitzer/Rhodes, CC64 sustain-tail piano roll)
- **Bass** (Unified `DI <-> Amp`, dynamic kick clarity)
- **Drums** (Named kit groove grid, native Roland TD-27KV CC4/CC16/choke profile, 28-channel USB stem sub-lanes)

### Four Single-Keystroke Lenses (`Cmd+1` to `Cmd+4`)
1. **`Cmd+1` Write (Songbook View):** Song sections, whole-song Chord & Lyric sheet, Capo transposition helper, Ideas Scratchpad, non-linear Section Jam Variations, and Chord-Aware Scratch Bandmate.
2. **`Cmd+2` Track (8-Foot Performer View):** Across-the-room high-contrast Lyric & Chord Teleprompter, input level bars, unmistakable red "Recording" state with bar and take numbers, and zero small mixer widgets.
3. **`Cmd+3` Sculpt (Context-Morphing Split View):** Compact 6-Part timeline above; lower precision editor automatically morphs for Vocals (Swipe-to-Comp + offline surgical note-blob pitch repair), Drums (TD-27 kit grid + CC4/CC16), Keys (CC64 piano roll + B3 drawbars), or Guitars/Bass (transient warp + Master Human Pocket).
4. **`Cmd+4` Stage & Master:** Interactive 2D Spatial Soundstage Canvas (L/R pan + Studio Room depth), Band Part faders, Mixes, ITU-R BS.1770-4 LUFS/True-Peak metering, and Auto-LUFS-matched Reference A/B Deck.

### Zero-Patchbay Declarative Signal Graph
No `Bus 1–32`, no `Aux Return` tracks, no pre/post-fader send slots, no sidechain key-bus dropdowns, no floating plugin windows, and no multi-tool cursor palettes. Musical intent compiles directly into a sample-accurate PDC Rust DSP graph:
- **Shared Studio Room + Distance** (`Wood Barn Studio`, `Tight 70s Dry Booth`, `Warm Vocal Plate`)
- **Hierarchical Band Part Submixes**
- **Universal Inline Parallel `Blend %` + Auto-Gain Match**
- **Declarative `+ Make Room For...` Dynamic Clarity**
- **Cumulative 3-Stage Tone X-Ray** with Two-Tier Musical Goal cards & `150–350 Hz` warmth collision assistant

---

## Locked Apple Silicon Architecture

- **Target Hardware:** Mac with **M5 Apple Silicon** and **24 GB unified memory** (`arm64` native macOS)
- **Real-Time Audio & DSP Kernel:** **Rust** (NEON SIMD + Apple Accelerate `vDSP` FFI, `AudioWorkgroup` P-core scheduling, lock-free RCU DAG, direct-from-disk SSD streaming)
- **Native UI & Graphics:** **SwiftUI** + **AppKit & Metal (`CAMetalLayer`)** at 120 Hz ProMotion, XPC out-of-process AUv2/AUv3/CLAP/VST3 hosting, bridged to Rust via a C ABI with lock-free state readback
- **Budgets:** `<= 5.0 ms` round-trip at `48 kHz / 64 samples`, `128+` simultaneous `32f` streams (`64f` summing) under `< 40%` M5 CPU and `< 1.5 GB` resident RAM

### Reference Hardware Peripherals
- **MOTU UltraLite-mk3 Hybrid** (10-in/14-out CoreAudio + 5-pin DIN MIDI + Monitor Feedback Safety Latch + `"More Me"` cue tilt)
- **Roland TD-27KV V-Drums** (USB MIDI CC4/CC16/choke + 28-channel USB Audio aggregate mode + Master Human Pocket)
- **Yamaha P-60 Keyboard** (External Instrument MIDI+TRS return with latency offset & CC64 sustain tails)
- **M-Audio Oxygen 25** (Plug-and-play transport + one-click MIDI Learn on 8 knobs)

---

## Build, Real-Time Sanitizer & `daw-cli` Quickstart

```bash
# Run unit & zero-allocation integration tests
cargo test --workspace --all-targets

# Run with Clang/LLVM RealtimeSanitizer (RTSan) enabled (includes negative check)
RTSAN_ENABLE=1 cargo test --workspace --all-targets

# Run automated headless DSP verification suite (< -130 dBFS null gates,
# Dirac-impulse PDC 0-sample drift, sidechain PDC, 1000-track 64f summing,
# serial-vs-parallel bit identity, SSD streaming null / underrun / restart / open files,
# BWF capture TimeReference, click accuracy, Tap Tempo, 128-stream RAM budget,
# safety latch, headphone limiter, cue tilt, unprinted reverb, hardware-direct
# mode, MIDI timing,
# .songproj round trip, undo across restarts, torn journal, newer format,
# tempo map round trip, curves, odd bars, block size, cues off the mains,
# song playback null, takes at another sample rate, clip placement, crossfade power, locate,
# click-free play/stop/locate, voices of a vocal stack in place and stepping back,
# two microphones against each other and lined up again, a song and a take through the app bridge, 1000 clips, studio room, making room,
# EQ curves, null, dynamics and automation, spectrum levels and masking,
# compressor curves, null, release and automation, saturation harmonics, null,
# wrong notes and automation, cabinet null, timing, sample rates, files and
# automation, amp tone, overdrive, wrong notes and automation,
# de-esser curve, null, level and automation,
# drum gate curve, null, timing and automation,
# transient shaper curves, null, hits and automation,
# reverb decay, null, silence and automation,
# convolution reverb null, timing, files and automation,
# delay timing, null, ducking and automation,
# tremolo beat and depth, phaser notches, modulation null and automation,
# electric piano and synth pitch, silence, velocity, block size and cost,
# tuner notes, strobe and silence,
# mix changes over a song and its fade-out,
# organ pitch, silence, block size and cost,
# gain levels, null and automation,
# effects in songs: null, timing, sound, block size and edits,
# notes in songs: sound, timing, null, block size, locate and edits,
# sampler null, pitch, choice of regions, block size and broken files,
# export dither, rate conversion, block size and stems,
# loudness and true-peak limiter)
cargo run -p daw-cli -- verify

# Render a saved song as it plays
cargo run --release -p daw-cli -- project render "River.songproj" --out test-renders/river.wav

# Render a deterministic Open-G Broadcast WAV (BWF) offline
cargo run -p daw-cli -- render --output test-renders/folk.wav --scene folk-chord --sample-rate 48000 --duration-secs 1.0 --bit-depth 32f

# Benchmark the dynamic audio DAG (128 Band Part lanes, 3 DSP workers + audio thread)
cargo run --release -p daw-cli -- graph-bench --tracks 128 --workers 3 --buffer-size 128

# Stream 128 stereo clips from SSD in real time (reports RAM, underruns, DSP load)
cargo run --release -p daw-cli -- stream-bench --streams 128 --buffer-size 128

# Render the sample-accurate metronome (headphone cue bus) to a BWF
cargo run --release -p daw-cli -- click --output test-renders/click.wav --bpm 97 --sample-rate 44100

# Render the monitor mix (mains behind the safety latch, headphone cue) to BWF
cargo run --release -p daw-cli -- monitor --mains test-renders/mains.wav --cue test-renders/cue.wav
```

Before a merge, run `./scripts/check-mac.sh --report` on a Mac with Xcode, with the pull request's branch pushed. It runs the tests, RTSan, `daw-cli verify`, the app's tests and the benchmarks on a clean copy of the last commit, and shows the result on GitHub as "Mac checks". It keeps the Mac busy, so not while recording, and it runs the commit's code as you, so only on commits you trust. GitHub checks pull requests on Linux only, and `main` on its own Macs once a night.

Run `./scripts/verify-p2-1.sh` to execute formatting, Clippy (`-D warnings`), tests, RTSan, Clippy for the `aarch64-apple-darwin` target, `daw-cli verify`, the 128-track graph bench, the 128-stream SSD bench and a monitor render in one command.

### Audio graph architecture (P1.2)

- **`GraphSpec` → `CompiledGraph`** (`tonewood-kernel/src/graph.rs`): arbitrary Band Parts, sub-lanes, group buses, parallel splits and sidechains with no hard track cap. Compilation (off the audio thread) detects cycles, assigns topological levels, and inserts pre-allocated compensation delays on every edge for automatic sample-accurate PDC.
- **32f / 64f precision:** inserts run at 32-bit float; `GroupBus` and `MasterOutput` sum at 64-bit double.
- **RCU pointer swap** (`rcu.rs`): new graphs are published as `Box` pointers over a lock-free SPSC queue, swapped in at block start, and the old graph is returned on a retire queue and freed off the audio thread.
- **Parallel scheduler** (`scheduler.rs`): nodes within a level are claimed by pre-spawned workers through a single lock-free CAS word; the audio thread participates and only spins (no locks/syscalls). On macOS, workers join the CoreAudio IO `os_workgroup_t` (wired to the HAL in P1.4).

### Streaming, capture & click architecture (P1.3)

- **Direct-from-disk SSD streaming** (`tonewood-kernel/src/streaming.rs`): each clip keeps only a decoded transient head in RAM (96 KB default, 64–128 KB, raised to two maximum-size audio blocks where channel count or block size needs more); a background `DiskStreamer` thread tops up a per-voice lock-free `f32` ring (`sample_ring.rs`). 128 stereo streams use ≈ 40 MiB resident, far inside the 1.5 GB budget.
- **Underruns** output silence, are counted in `StreamTelemetry`, and the missed samples are discarded when they arrive so the voice never drifts off the timeline. **Restart from top** uses a lock-free request → ack → drained handshake covered by the resident head (glitch-free).
- **Open files:** a `DiskStreamer` holds at most 160 files open, however many clips it streams, so it fits under the macOS limit of 256. Files open and close on the disk thread, a ring ahead of the sound; a clip that fits in its resident head needs none after loading. A file that is missing or changed when it is opened again counts as an I/O error in `StreamTelemetry`, and its clip is silent until the next restart or locate.
- **BWF capture** (`capture.rs`, `tonewood-dsp/src/wav_stream.rs`): the audio-thread `CaptureTap` interleaves armed inputs into a lock-free ring; a `CaptureWriter` thread streams 24-bit PCM or 32-bit float Broadcast WAV to a pre-created file and stamps the punch-in frame as the `bext` `TimeReference`. A take must be armed before punch-in. Overflow never blocks: dropped frames are counted and written as exactly that much silence, keeping the timeline. While recording, the header is patched about every second (data synced about every five) so an interrupted take stays readable; a write error finalizes what reached the disk.
- **Metronome** (`tonewood-dsp/src/click.rs`): beat `k` lands at `ceil(origin + k · samples_per_beat)` (no accumulation ⇒ zero drift over hours at non-integer tempos), `set_bpm` changes tempo live on the next beat (even if a loop jump comes first) and is remembered so a rewind replays the same grid, `set_song_bpm` sets the whole grid from origin 0, bar accents, cue-only routing by default (mains stay silent). `TapTempo` averages up to 8 taps and resets after a gap of more than one beat at 20 BPM (3 s) plus 150 ms.

### Monitoring, cue & MIDI architecture (P1.4)

The CoreAudio and CoreMIDI bindings are type-checked for Apple Silicon but **have not yet been run on an audio interface or MIDI device**; [`docs/HARDWARE_TEST_P1_4.md`](docs/HARDWARE_TEST_P1_4.md) is the checklist for that.

- **Hardware session** (`tonewood-kernel/src/session`): one callback object runs capture, streamed voices, graph, click, MIDI and then the monitor engine, the only writer to device outputs. Punch-in is refused until the arm has been applied and, for a mic, the speakers are fully muted. Device removal, format or rate changes and sleep stop the session until it is reopened. Processor overloads are only counted, so a take keeps recording through one.
- **macOS layer** (`tonewood-macos`): one device by UID, which needs outputs but not inputs (no aggregate devices yet), float32 streams only, and hot-plugged multi-port MIDI input. Elsewhere it reports "unsupported".
- **`daw-cli`** hardware commands (macOS): `devices`, `io-label`, `tone`, `latency`, `latch-test`, `record`, `midi-monitor`. Test signals ask first and never exceed -20 dBFS.
- **Headphone limiter:** zero-latency, -1 dBFS sample peak, headphone mix only.

- **Monitor Feedback Safety Latch** (`tonewood-kernel/src/monitor`): starts engaged; engaged whenever a Mic or Unknown input is record-armed. It is the last stage on every output not set to Headphones, reaches exact zero within 5 ms, and reopens after a 250 ms hold with a 20 ms fade. Mic and Unknown inputs are never software-monitored to those outputs.
- **Limit: CueMix.** MOTU hardware direct monitoring is mixed inside the interface. **Software cannot mute it**; if CueMix sends a mic to the main outputs it will feed back regardless. The monitor status flags hardware-direct mode with a mic armed so the UI can warn.
- **Headphone cue:** "More Me <-> More Band" attenuate-only tilt and a headphone-only Comfort Reverb that is never recorded. In hardware-direct mode the software cue omits the dry input.
- **I/O aliases** (`aliases.rs`): versioned text file, replaced atomically. The MOTU UltraLite-mk3 Hybrid name template assumes a channel order that is **unverified on hardware**, so all its kinds and roles are Unknown until confirmed.
- **MIDI** (`midi`): MIDI 1.0 byte-stream and UMP channel voice parsing, one lock-free ring per port, time-ordered merge with sample offsets; a port that overflows is reset (sustain off, all notes off).

### The macOS app (P2.1, first version)

On a Mac with Rust and Xcode 16 or later (Xcode's command line tools are enough to build, but not for `swift test`):

```bash
./scripts/build-app.sh && open target/Tonewood.app
# To look around without an audio interface:
open target/Tonewood.app --args --simulated
```

**What only a person can check** is in [`docs/HUMAN_TESTS.md`](docs/HUMAN_TESTS.md): steps and expected results for each feature, by issue.

**What works:** creating, opening and saving `.songproj` songs, changing their title, key, tempo and time signature with undo that survives restarts, the four lenses (`Cmd+1` to `Cmd+4`), the `Cmd+K` command palette, choosing the audio interface and saying what is plugged into it, hearing an input in the headphones with balance and reverb, live input level in Track, and Play, which plays the song's recordings on the speakers and headphones and the click in the headphones, following the song's tempo and time signatures. Sculpt's timeline shows the song's sections and its recordings with their waveforms, twelve bars at a time, following Play. It scrolls sideways, and clicking a section or a bar moves the playhead there; so do `Cmd+K` (“Go to Chorus”) and `Option+Cmd+←` and `→`. Each part has Mute, Solo and its level in its header, heard while they change; from the keyboard they are in the Part menu and in `Cmd+K` (“Mute Drums”).

Recordings play as mixed in the song file, and edits are heard without stopping. They need to share one sample rate: the app opens the interface at that rate, and says so if it can't. One whose file is missing or damaged is amber on the timeline and says why. Those of a part that sound together, such as two mics, are drawn as one.

Every change saves itself. The app opens the last song when it starts, and asks before quitting if changes could not be saved.

**Sections and arrangements:** Write shows the song's sections in a row. "Add a section" puts one at the end, over whatever is recorded there. Drag a section to move it, or open it to move, duplicate, lengthen, rename or delete it; `Cmd+K` does most of these too (“Move Chorus 1 earlier”). Its bars of every recording go along: a take that crosses into another section is cut at the bar line, with a 10 ms crossfade where the two sides no longer belong together, and plays uncut again when they do. What starts less than a quarter note before a section goes with it as a pickup, and what rings on for less than that is left to ring. MIDI notes that cross a bar line are not cut yet. "+" beside Arrangement makes a copy of the order to change, and A and B switch between them, also while the song plays. Both use the same recordings and words, so a section made shorter, or its words changed, is so in both. Each of these is one undo step.

**Tempo and odd bars:** a section's menu in Write also sets how it is played. It can be a few bpm faster or slower than the song, or have a tempo of its own; when the song's tempo changes, it stays as far from it. It can slow down over its last 1, 2 or 4 bars, to three quarters of its tempo. "Time" counts all of it in another time signature, and "Last Bar" only the last one, such as a single 2/4 bar before the chorus. The click, the bars and the words follow. Recordings are not stretched: they keep the speed they were played at. A song file can say more than this, such as a tempo that goes up and down; such a section shows "its own tempo" and is left alone.

**Words and chords:** "Add words" under a section takes a line for each phrase, with each chord in brackets before the word it changes on: `[G]We left the [Em7]porchlight`. Chords are spread evenly over the line's bars; `|` says where bars begin, and a dot stands for a beat without a change. With a capo, chords are typed and shown as they are fingered, and stored as they sound. Track shows the phrase being played as large as fits, the chord of the moment lit up, and the next phrase below; without any words it shows the bar and beat as before. Not built yet: chords found by listening, the ideas drawer and the scratch band. **Nobody has read the Track view from across a room yet.**

**Tone:** the strip at the bottom of Sculpt shapes the selected part with a few sliders named for what they do, such as Body, Pick detail, Strum glue and Tape warmth, and “Make room for” the vocals and the kick. They are heard as they move, and one drag is one undo step. Each shows and sets a value the song has anyway: the gain of a band of the part's EQ, or how much there is of its compressor or its tape. So a slider also shows what was set elsewhere. The picture is what the part's EQ does (`tonewood_song_eq_curve`), not yet the sound itself. What each goal does to which part is in `app/Shell/Tone.swift`; it was chosen by judgment and **nobody has listened to it**. The other effects and their settings have no controls yet.

**Stage and levels:** `Cmd+4` shows the parts on a stage. Drag one, or its name, to the left or right to pan it, and up to move it back into the room. The arrow keys move the selected one by 5%, and so does `Cmd+K` (“Move Bass to the left”). All parts share one room: Wood barn, Tight dry booth or Warm vocal plate. A part at the front has none of it, and a new song has every part there. Beside the stage are the same levels, Mute and Solo as in Sculpt. Below it, the song can fade out over its last 2, 4, 8 or 16 bars, evenly to the ear (Smooth) or in a straight line; each arrangement has its own fade, which ends where the last section does. Everything is heard as it changes, and one drag is one undo step. Not built yet: changes for one section only, mixes to switch between, meters and loudness. **Nobody has tried the stage by hand or listened to it yet.**

**Recording:** Record (`R`) counts one bar in and then records on the selected part, from the start of the bar the playhead is in, until Record, Stop or Space. The menu beside it chooses the part and the input, or a pair for stereo. The take is recorded straight into the song's folder and placed where it was played, moved earlier by the latency the interface reports. Undo takes it out of the song and never deletes the file. A take that is cut short by the interface or a full disk is kept up to there. While recording, the song and the interface can't be changed. A second take on the same part plays along with the first until you choose between them.

**Input level:** a meter under the bar and beat, beside Record, shows how loud the input chosen for recording is, and says Too quiet (peaks under -24 dB of full scale), Level good or Too loud (-3 dB and up). The menu beside Record adds what to do about it, Set up inputs and outputs has a meter for every input, and Track has large bars. While a take is recorded, Too quiet turns amber like Too loud. A rest of up to six seconds between phrases does not count as quiet. The -24 dB is a first guess, to be tried with real players.

**Try again** (`Shift+R`, the ↺ beside Record, or `Cmd+K`) plays the same bars again with one press, while recording or after a take: it sets the last take on the selected part aside, goes back to the bar it started in, counts in and records the next. During the count-in it only starts the count over. A take set aside is off the timeline but stays in the song and its folder, and undo brings it back.

**Only some bars:** drag across bars on Sculpt's ruler, pick "Record only Chorus" in `Cmd+K`, or name them in the menu beside Record. Record then goes to one to four bars before them, plays the part's old recording up to there, records those bars and stops by itself after playing on for as long. If there is no bar before them, one is counted in. The old recording gives way with a 10 ms equal-power crossfade at each end; nothing outside the bars changes. The screen is red only during the bars themselves. Stopping before them leaves the song as it was. `Esc` forgets the bars.

**Over and over:** with bars chosen, "Repeat until I stop" in the menu beside Record (also in the Transport menu and `Cmd+K`) plays the run-up once and then those bars again and again without a gap, until Record, Stop or Space. Each pass becomes a take of its own, and all of them share one file. The last whole pass is heard; the lanes in Sculpt show the others. A last pass broken off in its first half is left out. The screen shows which pass it is. Undo takes out all the passes at once.

**Choosing between takes:** under the timeline, Sculpt shows every take of the selected part in a lane of its own, dimmed where another is heard. Drag across one to use it there, to the nearest beat, or press "Use here" for the chosen bars and "Use all" without any. Each choice is one undo step, and no recording is ever deleted. A take of a punch can be used outside its bars too, as far as it was played. Recordings on a lane within a part, such as a harmony, are left alone. "Fold" puts the takes away and leaves the room to the timeline.

**Changing recordings:** one cursor does it all on Sculpt's timeline, depending on where it is on a recording. Drag it to move it, an edge to trim it, a corner to fade it, and the line through its middle up or down for its volume. Moves and trims go from beat to beat, so a recording stays as far off the beat as it was played; hold Option to move freely. `Esc` gives up a drag. Right-click to split a recording or take it out; `Cmd+T` splits at the playhead, and `Cmd+K` does the rest there. Mics that are drawn as one change together. What a recording newly covers gives way, with a 10 ms crossfade, unless the two already played together. An edge inside a recording always has a short fade, and pieces that meet again as they were recorded play uncut. A recording can't be dragged to another part yet, and the timeline doesn't scroll along during a drag.

**Lanes:** the triangle beside a part's name in Sculpt opens its lanes under it, for the voices of a stack or the microphones of one instrument. "+ Add a lane" offers the usual ones for that part. Right-click a recording to move it to a lane, to a new one, or back out; where several sound together, each is moved by itself, and `Cmd+K` moves the one at the playhead. A lane has a blend and can be given a voice, which places it left or right as described under [Vocal stack](#vocal-stack-p22-headless). Two lanes that are no voices, such as a neck and a body mic, share one slider from one to the other. The cursor works on a lane as on a part, but changes only what is in that lane. Removing a lane leaves its recordings in the part. New takes still go onto the part, in no lane, so nothing steps back while recording yet.

**A MIDI keyboard's buttons and knobs:** the transport buttons of an M-Audio Oxygen 25 (third generation, as it leaves the factory) work at once: Play, Stop (again to go to the start), Record, Loop (repeat the chosen bars), Rewind (back a section, or try again while recording) and Forward. The numbers they send are taken from Ardour's map for that keyboard. For any other keyboard, and for all knobs, press "Teach" under Set up inputs and outputs, or right-click a slider in the Tone Strip, and move the button or knob. Knobs set the level and tone of the selected part, or the balance in the headphones. A knob takes hold only once it has been turned to where the value is, so that nothing jumps. The keyboard is heard while the interface is on.

**Choosing an instrument:** in Sculpt, the panel below the timeline shows the selected part's takes or its instrument: an organ, an electric piano, a synth or none (a sampler is chosen with `daw-cli project instrument`). The organ has its drawbars its speaker (Chorale, Brake, Tremolo or Off), percussion (2nd or 3rd harmonic, soft, slow) and vibrato or chorus (V1 to C3), the electric piano tines or reeds, and the synth five sounds to start from. Each also has a few sliders; `daw-cli project instrument` sets the rest. A change is heard in the song as it plays, faded over 10 ms, and a drag is one undo step. What you hold on a keyboard keeps sounding and glides to the new setting, so you can pull a drawbar under a chord; choosing another instrument, tines or reeds, or switching the organ's speaker on or off lets go of it. `Cmd+K` finds it all, such as "Organ speaker: tremolo". In a small window the Tone Strip makes way for it while the Mac's keyboard plays. Nobody has judged it by ear yet.

**Playing an instrument from a MIDI keyboard:** select a part and play. Its organ, electric piano, synth or sampler sounds, stopped or along with the song, through the part's effects, level, pan and room, with the sustain pedal, and with the pedal or mod wheel for the speed of an organ's rotary speaker. A part named after keys, organ, piano or synth that has no instrument yet is an electric piano; any other part without one is silent. Nothing has to be armed, and every connected keyboard plays the selected part, except on MIDI channel 10, which is for drum pads. Selecting another part lets go of all keys. Two things differ from the same notes in the song: they are not part of the song's fade-out, and no other part makes room for them, nor they for another. Effects stay on while you play, also the ones that work late (saturation and amp, 31 frames each, or 0.65 ms at 48 kHz). This has not been tried with a real keyboard, and nobody has listened to it.

**Playing without a keyboard:** `Shift+Cmd+K` (also in the Transport menu and `Cmd+K`) plays the selected part's instrument with the Mac's own keyboard. `A S D F G H J K L ; '` are the white keys from C up and `W E T Y U O P` the black ones; a strip at the bottom of the window shows them. `Z` and `X` change the octave, `C` and `V` how hard the keys are struck, and `Tab` held down sustains. `Space` and `R` still play and record. If the selected part has nothing to play, it starts on the part that notes go on. `Shift+Cmd+K` again, Done or `Esc` stops it. The keys go by their place, so on another layout than the US one the letters shown can differ from those printed on them. To the engine it is one more MIDI keyboard, on a port of its own (`tonewood_play_midi`), so Record and "Keep what I just played" take these notes too. Many keyboards can't tell some keys apart once three or more are down.

**Recording notes:** on a part that has an instrument, or is named after keys, organ, piano or synth, Record takes the notes you play and not the sound of an input. It counts in as for sound, and needs no microphone. The new notes take the place of those they were played over, from the bar it starts at to where you stop, or only in the chosen bars. That is one undo step, and if you play nothing the song stays as it was. "Try again" takes the last notes out first, and undo brings them back. To record the sound instead, as of a real piano, choose "Sound from an input" in the menu beside Record; that choice lasts until you open another song. Notes are not takes yet: the song doesn't keep earlier passes to choose from, and repeating bars records them once. It has not been tried by hand.

**Setting up inputs and outputs:** the Headphones menu chooses what you play through and the mic you sing into; the panel behind it (Transport menu, `Cmd+K`) also says what is plugged into each input, which can have a name, and where the outputs go, by stereo pair. Each device remembers its mic, the input it records and what its outputs feed, so choosing it brings all of that back. Tonewood knows the Mac's own speakers and asks once whether anything else with two outputs is headphones or speakers. It never guesses headphones, as only those stay on beside a live mic. Devices show up as they are connected. While the chosen one is away, Tonewood says so and plays through the Mac (its headphone jack if something is in it, or else its speakers), and goes back once the device returns and nothing plays or records. **Unplugging real headphones has not been tried by hand yet.**

**Playing without an interface:** a device with outputs only, such as the Mac's own speakers or headphones, works too. Everything plays through it, and notes can be recorded.

**Singing into a headset:** a Mac shows most headsets as two devices, headphones and a mic. Choose the headphones under Play through and the headset's mic under Sing into, and answer Headphones when asked; then record as with an interface. Tonewood joins the two in a private aggregate device, with the headphones' clock and drift correction for the mic. Use a headset with a cable: a Bluetooth headset's mic usually runs at 24 kHz or less, which Tonewood can't record at. If the headphones aren't set to Headphones they are silent while you sing, like any speaker.

**Recording with a MacBook alone:** choose its speakers under Play through and its microphone under Sing into. The speakers go silent while a take is recorded, so that the mic does not hear them, and come back to play it. To hear the song while you sing, plug in headphones, choose those instead, and answer Headphones when asked.

**Tried on a MacBook Air:** its own mic and speakers open as one device, and the app records a take and plays it, without overloads. That was checked automatically (`TONEWOOD_MAC_AUDIO=1 swift test --filter OwnMic`, which uses the mic for a few seconds and deletes the recording); recording and playing were also tried by hand. No headset has been tried. The latency the joined device reports has not been checked either, so a sung take may land a little early or late.

**Keeping what you just played:** while the interface is connected, the last two minutes of the input chosen for recording are held in memory, whether you record or not. "Keep what I just played" (in Write, the Transport menu and `Cmd+K`) puts the last stretch that holds a few seconds of sound, or of keys held down on a MIDI keyboard, on the selected part: where it was played, if that was along with the song, or else at the start of the bar the playhead is in. Notes go on the part for them: the selected one if it has an instrument or is named after keys, organ, piano or synth, or else the first such part. It gets an electric piano if it has no instrument, and the notes show on the timeline. If the selected part is that part and the input had sound too, only the notes are kept, or it would be heard twice; with Record set to sound for that part, only the sound is. With a silent input there are only notes and no file. The file in the song's folder holds all of the two minutes. Choosing another input or connecting again starts afresh. Nothing reaches the disk unless you ask.

**What does not:** zooming the timeline, changing a mix from section to section, measuring loudness, and exporting. The layout follows the UI prototype.

The app has no logic for audio: `app/Shell` asks the Rust engine through the bridge below and holds what the windows show, `app/UI` draws it, `app/App` starts it. `app/Shell` has no UI in it and is also tested on Linux:

```bash
./scripts/build-engine.sh && swift test    # drives the real engine on its simulated device
```

On a Mac, `TONEWOOD_PICTURES=<folder> swift test` also saves a picture of every view; CI keeps them as `app-pictures`.

### App bridge (P2.1, Rust side)

`tonewood-ffi` is the C ABI the SwiftUI/AppKit/Metal app will use; [`include/tonewood.h`](crates/tonewood-ffi/include/tonewood.h) and `module.modulemap` let Swift `import Tonewood`. **CoreAudio through the bridge has not been run on an audio interface.** On macOS, CI links and runs a small C and a small Swift program against it, on the simulated device.

- **One control thread** owns the device, session and MIDI. The app queues commands (each returns a request id, answered by exactly one result event), polls events, and copies a tear-free status struct every frame: state, latch, playhead with its host time, peak meters. No call waits for the control thread except destroy. The app never processes audio.
- **Safety** stays with the session: the bridge only retries a punch-in while the speakers are muting. A new input kind or output role on an open device applies at the next open; until then the status says so, software monitoring is switched off (a take in progress carries on), and arm, punch-in and turning monitoring on are refused. Saving labels never replaces a file that was not loaded first.
- **Songs** (`tonewood_song_*`) are handles beside the bridge: create, open, edit, undo, save, and the song as JSON. For drawing, they also give where sections and clips lie, when bars go by, and a recording's waveform piece by piece. Those that wait for the disk say so, and belong on a thread that may wait. Handed to the bridge, a song plays, with its tempo map driving the click. A thread of its own reads songs and takes in edits, so that no disk holds up Stop or a take. Until a song is ready the transport waits (`waiting` in the status), so the click and the recordings start on the same frame, and `TONEWOOD_EVENT_SONG` tells which recordings cannot be played.
- **Takes:** `tonewood_start_take` starts the armed take and the transport on the same frame, after a count-in on the song's own click. `tonewood_song_take_path` gives a free file in the song's folder, and `tonewood_song_add_take` places the finished take there, less `latency_frames` from the status. That is what the device reports; it has not been compared with a measured round trip.
- **Notes:** `tonewood_start_notes` starts the transport after a count-in with nothing armed, and `tonewood_end_notes` holds on to what was played on keyboards since, also after a fault. `tonewood_song_add_notes` puts that in the song, in place of the part's notes in a stretch of it.
- **Without recording:** `tonewood_keep_played` writes the last two minutes of the capture inputs to a file, on a thread of its own, and says which part of it was just played and where; `tonewood_song_add_played` puts that part in the song, with the notes played on a MIDI keyboard.
- **Events** that are never polled are eventually dropped and counted. Read meters and events from one place each, since reading consumes them.
- **Simulated device** (`tonewood-simulated`): listed only when asked for at creation and marked as simulated, for tests, previews and Linux. Its inputs are silent, or loop its outputs back.
- The header is generated: `TONEWOOD_WRITE_HEADER=1 cargo test -p tonewood-ffi --test c_abi` rewrites it, and the same test fails if it is stale.

### The `.songproj` song file (P2.2, headless)

`tonewood-project` holds the song model, one edit API with named undo steps, crash-proof saving and undo that survives restarts. The app uses it. On macOS only its automated tests have run, and it has not been tested against power loss. The format is in [`docs/SONGPROJ_FORMAT.md`](docs/SONGPROJ_FORMAT.md); `./scripts/verify-p2-2.sh` runs its gates.

```bash
cargo run -p daw-cli -- project new "River.songproj" --title "River"
cargo run -p daw-cli -- project info "River.songproj"
cargo run -p daw-cli -- project check "River.songproj"   # non-zero exit if damaged
```

An edit counts as saved once its journal record is synced; `Project::status` reports saved, saving or failed. After a failed write no further edits are accepted until a retry succeeds.

### Tempo, click and section cues (P2.5)

Each section can carry its own tempo (held or curved) and signature changes, and `tonewood-project`'s `Timeline` turns an arrangement into the `TempoMap` of `tonewood-dsp`. A click follows the map, and section cues (the next section's name, then a count) go to the headphone cue bus only. In the app both follow the song that plays, and cues are chosen under Headphones or with `Cmd+K`: nothing, a chime, or the section's name spoken by the Mac's own voice.

- **Never on the speakers or in a recording:** cues have a way of their own to the headphones, whatever the click is set to.
- **Counting in** before a section says its name, too. While bars repeat, what follows them is not announced.
- **A long name** goes on instead of the count. Until the voice has said a word, or if it can't, there is a chime.

None of it has been heard on an audio interface, and nobody has judged how loud the cues are or how the voice keeps time. `./scripts/verify-p2-5.sh` runs its gates.

```bash
cargo run -p daw-cli -- project info "River.songproj"    # section start times
cargo run -p daw-cli -- project click "River.songproj" --out test-renders/headphones.wav --cues
```

### Retrospective Capture (P2.4)

`tonewood-kernel/src/retrospective.rs` keeps the last 120 seconds of the recording inputs and all MIDI, so something played without recording can still be taken. A hardware session does this once `SessionConfig::retrospective_seconds` is set, armed or not, playing or stopped.

- **Taking it** copies the audio while the audio thread keeps writing; neither waits for the other. Nothing is removed, so it can be taken again, also after a device fault.
- **Its place in the song:** the transport's starts, stops and jumps are noted. `position()` lines the capture up with the last stretch played along with the song, and `write_wav` stamps it into a new Broadcast WAV. If the transport stood still throughout, there is no place.
- **What was just played:** `played()` finds the last stretch, with the song or without, that holds three seconds of sound above -50 dBFS or of keys held down, or else the one that holds most, and leaves out the silence around it. The level and the length were chosen by judgment.
- **MIDI** is cut so that it plays by itself: pedals, controllers, program and bend start as they were, a key already down at the start is left out, and what is still down at the end is let go.
- **Memory:** 24 MB for each recording input at 48 kHz (125 seconds, five of them spare for copying), and 2 MB for 131,072 MIDI events. If more were played, the oldest are gone and the capture says so.

The app keeps audio and notes with it (see "Keeping what you just played" above), corrected for the latency the interface reports. Notes that the song's instrument played live land where they were heard, so they sound the same when played back, to within one of the song's ticks (0.5 ms at 120 bpm). Notes of a keyboard with a sound of its own land where the keys were struck.

**Not there yet:** of the MIDI, only notes (but not a drum kit's, on channel 10), the sustain pedal and the mod wheel are used. The app cannot move or edit the notes yet. It has not run on an audio interface or with a MIDI keyboard.

### Playing a song (P4.1)

`tonewood-playback` plays a saved song's active arrangement: clips streamed from disk per source (a lane, or a part's clips without one) and mixed into Band Parts and the master, with level, pan, blend, mute and solo, clip gain and equal-power fades. Each part's distance moves it back into the song's one studio room (Wood Barn Studio, Tight 70s Dry Booth or Warm Vocal Plate); at distance 0 it is untouched. A part can make room for another part or lane ("+ Make Room For..."): it is turned down in the vocal presence or kick band only while the other is heard. Play, stop and locate fade for 10 ms instead of clicking. Edits, locates and mix changes work while it plays, and the number of open audio files is bounded however many clips there are. What the values mean is in [`docs/SONGPROJ_FORMAT.md`](docs/SONGPROJ_FORMAT.md#how-a-song-plays).

Level, pan, distance, blend and mute can change over the song (P6.1): by a mix snapshot assigned to a section, a curve, and a section adjustment on top, which arrive on the section's first downbeat, follow the tempo and move with their section. The song fade-out takes the whole mix, room included, to silence. The rules are in the same document. Songs can hold these settings, but only the fade-out can be made in the app, and none in `daw-cli` yet. The studio room, the amounts of room made, effects and the master cannot change during a song yet, and every section change takes 50 ms.

To judge "+ Make Room For..." and the studio rooms by ear, build a page that plays a short synthetic band with either, then open `test-renders/studio-rooms.html` in a browser:

```bash
cargo run --release -p tonewood-playback --example room_listening_test
```

The app plays songs through it, from frame 0 on, but has no controls for the mix yet, and **none of it has been heard on an audio interface**. A recording at another rate than the interface runs at is converted while it is read from disk, with the filter that export uses; new takes still have to be at the rate of the song's others. The Space control and looping are not applied; `project render` says which of the stored settings it left out. On macOS only its automated tests run. `./scripts/verify-p4-1.sh` runs its gates.

```bash
cargo run -p daw-cli -- project render "River.songproj" --out test-renders/river.wav --bit-depth 24
```

### Vocal stack (P2.2, headless)

A lane can say which voice it is: lead, double, or high, mid or low harmony. That is enough to place it. Two doubles go 80% left and right, harmonies 50%, and the lead and any odd one out stay in the middle. A pan set by hand wins over that. Songs without voices or lane pans sound bit for bit as before.

While a double or a harmony is recorded, the others can step back by 9 dB, so that whoever sings hears the lead and their own voice (`Player::set_recording`). It is not saved in the song or part of an export.

```bash
cargo run -p daw-cli -- project lanes "River.songproj" add --part Vocals --name "Top line" --voice high
cargo run -p daw-cli -- project lanes "River.songproj" set --id 41 --pan -300     # or auto
cargo run -p daw-cli -- project lanes "River.songproj"                             # who is where, with ids
# What the singer hears while recording lane 41
cargo run -p daw-cli -- project render "River.songproj" --out test-renders/cue.wav --recording 41
```

The rules are in [`docs/SONGPROJ_FORMAT.md`](docs/SONGPROJ_FORMAT.md#how-a-song-plays). The widths and the 9 dB were chosen by judgment, and **nobody has listened to them**. In the app, lanes get their places, but it still records onto parts and not onto lanes, so nothing steps back while recording. Lane pans cannot change over a song.

### Do two microphones add up? (P2.2, headless)

A guitar with a microphone at the neck and one at the body, or a bass with a DI and an amp, is recorded onto lanes of one part. If one of them hears the sound later than the other, or upside down, parts of it cancel when they are mixed. `project phase` compares the lanes of each part and says so:

```bash
cargo run --release -p daw-cli -- project phase "River.songproj"
#   Neck and Body, from 0:04.0 (Take 3 and Take 4):
#     Body comes 0.92 ms (44 frames) after Neck. 3.4 dB is lost; lined up, 0.1 dB
#     To put it right: lanes ... set --id 12 --shift -44
cargo run -p daw-cli -- project lanes "River.songproj" set --id 12 --shift -44   # or --turned-over yes
```

- **What it says:** in step, turn one over, line them up, or both, whichever is the least that helps. Two performances are told apart and left alone.
- **What it compares:** the recordings, where the song puts them, for each two takes that play together. Clip gains, fades, effects and blends do not count, so the answer stays the same as the blend moves. An effect can shift the sound too, and that is not seen.
- **What "lost" means:** how far the sum is below the same two sounds perfectly in step, both equally loud. A loss is left alone if putting it right would win less than 1 dB.
- **Reach:** one may be up to 43 ms late. Voices of a vocal stack are not compared, nor are clips without a lane.

A lane can be turned over and moved by up to 200 ms at 48 kHz, in whole frames. That is saved with the song, can be undone, and applies to all of the lane's recordings, before its effects; the notes of an instrument stay. If the microphone moved between takes, one setting cannot suit them all.

**The app has lanes, but not this check yet**, and its timeline draws a moved lane where its clips are. A single steady note leaves open how late one is. It was tested with made-up strings and noise, **not with real microphones**, and the limits of 1 dB and of what counts as one performance were set by judgment.

### Effects in songs (P4.3, headless)

A Band Part and each of its lanes can have up to 16 effects in a row, saved in the song and heard when it plays or is rendered: EQ, compressor, de-esser, drum gate, transient shaper, saturation, guitar and bass amp, chorus, phaser, tremolo, delay, reverb and gain. A lane's come before its blend, and a part's before room is made in it and before its fader. Each has a blend with the direct sound and can be bypassed. Delays follow the song's tempo map, and so do chorus, phaser and tremolo when they are set to a note: the top of the wave is on the beat, wherever playback starts.

- **Timing:** saturation and the amp each work 31 samples late, so what goes into them is read that much ahead from disk. Everything still comes out on its frame, whatever the chains around it, and it adds no latency to playing a song.
- **Editing while it plays:** what is added, moved, bypassed or removed fades, and other parts are not touched.
- **Endings:** a render goes on until echoes and reverbs have died away. A stop or a locate empties them.
- **Without effects**, or with all of them bypassed, a song sounds bit for bit as before.

```bash
cargo run -p daw-cli -- project effects --kinds          # every setting and its range
cargo run -p daw-cli -- project effects "River.songproj" add --part Vocals \
  --kind compressor --set character=opto --set threshold_centi_db=-2400
cargo run -p daw-cli -- project effects "River.songproj" # what there is, with ids
cargo run -p daw-cli -- project effects "River.songproj" set --id 41 --blend 700
```

The units, and what each setting means, are in [`docs/SONGPROJ_FORMAT.md`](docs/SONGPROJ_FORMAT.md#effects). There is no UI for it, and nobody has listened to it. The cabinet and the convolution reverb cannot be used in songs yet, as a song has no place for their impulse responses; so an amp in a song is heard without a speaker, bright and buzzy. A wave set in Hz starts at its top wherever playback starts, effects cannot change over a song, and there are none on the master.

### Notes and instruments in songs (P3.4, headless)

A song can hold notes, and a Band Part or lane an instrument that plays them: the [organ](#tonewheel-organ-and-rotary-speaker-p34-headless) with its rotary speaker, the [electric piano or the synth](#electric-piano-and-synth-p34-headless). They are heard when the song plays, is rendered or is split into stems, and go through effects, blend, room and fader as recordings do.

- **Timing:** notes follow the tempo map and move with their section. Each sounds on its frame, though the organ works 31 and the electric piano 15 frames late.
- **Pedal:** controller 64 is the sustain pedal, and on the organ it switches the rotary speaker between slow and fast, as controller 1 does too.
- **On the disk thread:** instruments are played ahead of time into the same buffers as recordings, so they add nothing to the audio thread. The disk thread has to keep up instead: ten held keys took it about 2% of one core per instrument on a shared Linux VM.
- **The same from anywhere:** after a rest long enough for all sound to die away, an instrument starts afresh. So a render, a locate and an edit while playing all give the same samples. A locate far into a passage without such a rest takes a moment: up to about 0.2 seconds for each instrument.
- **Songs without notes** sound bit for bit as before.

```bash
cargo run -p daw-cli -- project instrument --kinds       # every setting and its range
cargo run -p daw-cli -- project instrument "River.songproj" set --part Vocals \
  --kind electric_piano --set model=reed --set bark=700
# Times are in quarter notes, from the start or from a --section
cargo run -p daw-cli -- project notes "River.songproj" add --part Vocals \
  --chords C,Am7,Fmaj7,G --pedal 0-3.9,4-7.9
cargo run -p daw-cli -- project notes "River.songproj" add --part Vocals --at 16 \
  --notes C4:100,E4@1+0.5
cargo run -p daw-cli -- project render "River.songproj" --out test-renders/river.wav
```

The rules and units are in [`docs/SONGPROJ_FORMAT.md`](docs/SONGPROJ_FORMAT.md#notes-and-instruments).

**The sampler:** `--kind sampler --set library="Pianos/Upright.sfz"` has a part play an SFZ file or a folder of WAV files, in the song and from a MIDI keyboard. The song links to the samples and does not copy them; if they are gone when it is opened, it says so and plays the rest. The starts of a library's samples take at most 256 MB of memory, once for all parts that use it.

**Not done:** recording notes with the Record button, reading MIDI files, the piano roll and any other UI, choosing a library in the app, and copying one into the song. Settings cannot change over a song, and there is no pitch bend. After a live edit more than 60 seconds into a passage without a rest, or after a live locate more than 10 seconds into one, the sound may not continue exactly, which could click. Nobody has listened to it.

### The channel EQ (P4.3, first headless part)

`ParametricEq` in `tonewood-dsp` has 12 bands: bell, shelves, tilt, notch, and cuts of 12 to 96 dB per octave, each on the stereo signal or only its middle or sides. Bands with a gain can be dynamic, turning their range down or up when it gets loud. It adds no latency, and its curves follow the analog ones up to the top of the spectrum instead of being squeezed there: at 44.1 kHz, bells and shelves of up to 12 dB are within 1.6 dB of them for bands up to 16 kHz, and much closer lower down. Settings can change at any time without clicks and with the same result at any block size, and `response_db` gives the curve to draw.

```bash
# Rumble out, 3 dB less mud, and up to 6 dB less 3 kHz when it gets loud
cargo run -p daw-cli -- eq --input take.wav --output test-renders/take-eq.wav \
  --band lowcut:80:24 --band bell:250:-3:1.2 --band bell:3000:0:2:-30/4/-6
```

Songs [can use it](#effects-in-songs-p43-headless), but nothing draws it yet, and nobody has judged it by ear.

### The spectrum analyzer (P4.3, headless)

`SpectrumAnalyzer` in `tonewood-dsp` gives the level at 241 points from 20 Hz to 20 kHz, each a sixth of an octave wide, about 45 times a second. One before and one after the EQ make its two traces. `Spectrum::hidden_by` estimates where other parts cover a part up, and by how many dB, from a simple model of hearing. For live audio, `spectrum_tap` in `tonewood-kernel` only copies samples on the audio thread; the FFT runs on the thread that draws.

```bash
# The average spectrum before and after an EQ, and where two other parts hide it
cargo run -p daw-cli -- spectrum --input guitar.wav --band bell:250:-3:1.2 \
  --against vocal.wav --against organ.wav --csv test-renders/guitar.csv
```

Below about 200 Hz it separates sounds no better than 23 Hz apart, and noise there reads too high, by 7 dB at 40 Hz; tones do not. **Nothing draws it yet**, and the masking estimate has not been compared with what people hear.

### The compressor (P4.3, headless)

`Compressor` in `tonewood-dsp` turns loud passages down in one of four characters. They differ in how they listen and let go:

- **VCA:** clean and even. The very front of a hit gets through.
- **FET:** catches every peak, within a sample or two if asked to.
- **Opto:** sets in gradually, and lets go more slowly the longer and harder it has been working.
- **Bus Glue:** for a mix or Band Part. Lets go quickly after a peak and slowly after a long loud passage.

It adds no latency, keeps the stereo image in place, and leaves anything below the threshold bit for bit. The lows can be kept out of what it listens to. Settings can change at any time without clicks and with the same result at any block size, and `output_db` gives the curve to draw.

```bash
# Even out a vocal, brought back to the loudness it had, to compare fairly
cargo run -p daw-cli -- compress --input vocal.wav --output test-renders/vocal-opto.wav \
  --character opto --threshold -24 --match
```

The characters are about movement only: the harmonics that such hardware adds are left to the saturation effect. They are not modeled on particular units, and nobody has judged them by ear. Songs [can use it](#effects-in-songs-p43-headless).

### Tape and tube saturation (P4.3, headless)

`Saturator` in `tonewood-dsp` rounds off what is loud, which adds harmonics, and leaves quiet sounds as they were. `drive` says how far down it reaches: more drive is quieter, not louder, and `output-gain` makes up for that.

| Character | Adds | Highs |
|---|---|---|
| `tape` | odd harmonics | rounded off sooner than lows, so loud, bright sounds get softer |
| `tube` | even and odd harmonics, the octave first | the same as lows |

The bending happens at 8 times the sample rate (4 times at 88.2 and 96 kHz) to keep out wrong notes. The effect is always 31 samples late (0.6 ms at 48 kHz), which it reports. The sound itself is only delayed, and what the bending changes is added to it: `blend` is an exact mix without phase trouble, and at 0, or switched off, the audio is bit for bit the same.

```bash
# Warmth on a vocal, as loud as before
cargo run -p daw-cli -- saturate --input vocal.wav --output test-renders/vocal-tape.wav \
  --character tape --drive 9 --match
```

These are simple curves, not models of particular machines: there is no hiss, flutter, head bump or hysteresis. Up to 12 dB of drive, wrong notes from a 7.9 kHz tone at -6 dBFS stay about 100 dB below it. At the full 24 dB, on tape, they come up to 44 dB below it; lower tones stay much cleaner. Nobody has judged it by ear. Songs [can use it](#effects-in-songs-p43-headless).

### Speaker cabinets (P4.3, headless)

`Cabinet` in `tonewood-dsp` plays a guitar or bass amp through a speaker cabinet, from a `.wav` impulse response of one. It adds no latency; silence at the start of a file does, and the command shows where the response is loudest.

- **Files:** 16, 24 or 32-bit, mono or stereo, at 44.1, 48, 88.2 or 96 kHz. They are converted to the song's sample rate, which keeps their sound within 0.01 dB up to 18 kHz. Anything after 200 ms fades out.
- **Level:** recordings of cabinets differ a lot in loudness, so all are brought to the same average level between 80 Hz and 5 kHz.
- **Changing cabinets** crossfades for 20 ms. A `CabinetIr` is prepared away from the audio thread, and the old one is handed back to be freed there.

```bash
# A recorded amp without its speaker, through a cabinet, as loud as before
cargo run -p daw-cli -- cabinet --input amp.wav --ir cab.wav \
  --output test-renders/amp-cab.wav --match
```

No cabinets are included, and it has only been tested with made-up responses, not recorded ones. **No song can use it yet.**

### Guitar and bass amps (P4.3, headless)

`Amp` in `tonewood-dsp` sends a clean recording (DI) through a chain of tube-like stages that overdrive one another, with bass, mid and treble before the last one.

| Kind | For | Gain from 0 to 10 |
|---|---|---|
| `clean` | scooped mids, bright highs | clean, to breaking up when played hard |
| `crunch` | forward mids | breaking up, to full overdrive |
| `lead` | long, singing notes with tight lows | overdriven throughout |
| `bass` | bass, with the lowest notes kept whole | clean, to a growl |

**It has no speaker**, so on its own it is bright and buzzy, like the output of a real amp. A speaker cabinet belongs after it.

It runs at 8 times the sample rate (4 times at 88.2 and 96 kHz) and is always 31 samples late (0.6 ms at 48 kHz), which it reports. Switched off, the audio is bit for bit the same. More gain is louder until it is fully overdriven; `--match` keeps the loudness of the recording.

```bash
# An overdriven rhythm guitar, as loud as the DI was
cargo run -p daw-cli -- amp --input guitar-di.wav --output test-renders/guitar-crunch.wav \
  --kind crunch --gain 5 --treble -2 --match
```

These are simple stages voiced for a purpose, not models of particular amps: there is no sagging power supply, hum or noise, and no reverb or tremolo. High gain also brings up the noise of the recording. At full gain, wrong notes from tones up to 4.7 kHz at -12 dBFS stay at least 88 dB below them. An amp takes 2 to 3% of one core at 48 kHz on a Linux VM. It has no blend of its own; in a song it gets one. The voicing was set by judgment, **nobody has listened to it**, and it has not been tried with a real guitar or bass. It can be used in [songs](#effects-in-songs-p43-headless).

### The de-esser (P4.3, headless)

`DeEsser` in `tonewood-dsp` turns down the highs of a voice while an "s" or "sh" sounds, and leaves everything below them alone. It compares the highs with the whole voice instead of a fixed level, so quiet and loud singing are treated alike. It adds no latency, keeps the stereo image in place, and is bit for bit out of the way in between. `listen` plays only what is being taken out, to find the right frequency.

```bash
# Soften the "s" of a vocal, by 6 dB at most; add --listen to hear what goes
cargo run -p daw-cli -- de-ess --input vocal.wav --output test-renders/vocal-soft.wav \
  --hz 5500 --threshold -8 --most 6
```

It has only met synthetic sounds so far: no real vocal, and nobody has judged it by ear. Songs [can use it](#effects-in-songs-p43-headless).

### The drum gate and expander (P4.3, headless)

`DrumGate` in `tonewood-dsp` turns a drum's microphone down between its hits, so that the rest of the kit does not come through. At its highest ratio it is a gate; at a low one it is an expander, which turns quiet sounds down more the quieter they are. It opens at the threshold and closes a set distance below it, after a hold, so that a ringing drum does not make it flutter. What it listens to can be narrowed to the drum's own range, and `listen` plays just that.

It adds no latency, keeps the stereo image in place, and is bit for bit out of the way while open. Having no latency also means that it cannot open before a hit: at the default attack of 0.1 ms, a hit that starts at its very top loses about 0.6 dB of its peak.

```bash
# Close a snare's microphone between hits, without letting the hi-hat or kick open it
cargo run -p daw-cli -- drum-gate --input snare.wav --output test-renders/snare-gated.wav \
  --threshold -24 --most 30 --key-low-cut 120 --key-high-cut 2000
```

It has only met synthetic drums so far, and nobody has judged it by ear. It listens to its own microphone only: another drum cannot open or close it. It can be used in [songs](#effects-in-songs-p43-headless).

### The transient shaper (P4.3, headless)

`TransientShaper` in `tonewood-dsp` makes the front of each hit harder or softer, and the tail after it longer or shorter, by up to 24 dB each. It has no threshold: it compares the sound with how loud it was a moment ago, so quiet hits are shaped just as much as loud ones, and a steady sound is left alone. `attack-time` and `sustain-time` say how long a front and a tail are.

It adds no latency, shapes a hit from its first sample, and keeps the stereo image in place. With both at 0 dB, or switched off, it is bit for bit out of the way.

```bash
# More snap and less ring on a snare, 6 dB lower to make room for the peaks
cargo run -p daw-cli -- transient --input snare.wav --output test-renders/snare-snap.wav \
  --attack 9 --sustain -8 --output-gain -6
```

Turned up, the front of a hit gets a higher peak: there is no limiter in it. Turned up, the tail also brings up whatever bleed is under it. Following every rise at once gives a swelling tone faint overtones: with a 300 Hz tone swelling by 18 dB five times a second, what they add above 8 kHz peaks 53 to 63 dB below it, the most at the highest settings. It has only met synthetic drums so far, and nobody has judged it by ear. It can be used in [songs](#effects-in-songs-p43-headless).

### The channel reverb (P4.3, headless)

`ChannelReverb` in `tonewood-dsp` puts one part in a room, a plate, a hall or the springs of a guitar amp. The direct sound is never delayed or filtered, and off or at a blend of 0 the audio stays bit for bit as it was.

- **Decay** is the time in which low and middle notes fall by 60 dB. At the **damping** frequency it takes half as long, and less above. Predelay, a low cut and the blend are the other controls.
- **Level:** at a blend of 1, every kind is about as loud as the direct sound, whatever the decay.
- **Changing it while playing:** values glide, and another kind takes over while the one before rings out. Switching it off fades it out within a few milliseconds and forgets the tail.

```bash
# A vocal on a plate; the file gets longer, for the end to ring out
cargo run -p daw-cli -- reverb --input vocal.wav --output test-renders/vocal-plate.wav \
  --kind plate --decay 1.6 --predelay 20 --blend 0.2
```

It is not modeled on particular rooms, plates or springs, and nobody has judged it by ear. A hall set to much less than a second is not accurate, as its echoes are too far apart. The result is always stereo, also from a mono recording. A real space is the convolution reverb's job, below. Songs [can use it](#effects-in-songs-p43-headless).

### The convolution reverb (P4.3, headless)

`ConvolutionReverb` in `tonewood-dsp` puts one part in a real space, such as a church, a studio or a plate, from a `.wav` impulse response of it. The direct sound is never delayed or filtered, and the reverb is not late either; silence at the start of a file is, and the command shows where the response is loudest.

- **Files:** 16, 24 or 32-bit, mono or stereo, at 44.1, 48, 88.2 or 96 kHz, converted to the song's sample rate. Anything after 10 s fades out. "True stereo" files with four channels are refused.
- **Level:** all are brought to the same level, so at a blend of 1 the reverb is about as loud as the direct sound, whatever the file.
- **Predelay, a low cut and the blend** are the controls, and values glide.
- **Changing the response** while playing: the next one needs about a third of a second to catch up with what was played before, and then fades in within 50 ms with its whole tail.
- **Cost:** at 48 kHz with a 2 s stereo response, about 1.4% of one core on a Linux VM and 10 MB of memory. The work is spread out, so that no callback has to do much more than another.

```bash
# A vocal in a church; the file gets longer, for the end to ring out
cargo run -p daw-cli -- convolve --input vocal.wav --ir church.wav \
  --output test-renders/vocal-church.wav --predelay 20 --blend 0.2
```

No impulse responses are included. It has only been tested with made-up ones, not recorded ones, and nobody has listened to it. **No song can use it yet.**

### The channel delay (P4.3, headless)

`ChannelDelay` in `tonewood-dsp` gives one part echoes in time with the song, which step back while the part itself plays. The direct sound is never delayed or filtered, and off or at a blend of 0 the audio stays bit for bit as it was.

- **Time:** a half, quarter, eighth or sixteenth note, straight, dotted or triplet, or anything from 1 ms to 2 s.
- **Tempo changes:** when the tempo drifts, the echoes slide along, which bends their pitch by at most 17 cents. When it jumps, or the note changes, the new time fades in within 30 ms and nothing is bent.
- **Feedback** sets how loud each echo is compared with the one before, and the two cuts make each one thinner and darker. With **ping-pong**, echoes alternate between left and right.
- **Ducking:** the echoes are turned down as far as the part is above the threshold, up to a limit, and come back at the release.

```bash
# Dotted eighths on a vocal at 96 BPM; the file gets longer, for the echoes to end
cargo run -p daw-cli -- delay --input vocal.wav --output test-renders/vocal-delay.wav \
  --note 1/8d --bpm 96 --feedback 0.35 --duck 9 --blend 0.25
```

`--note` takes `1/2`, `1/4`, `1/8` or `1/16`, with `d` for dotted or `t` for triplet; `--time` takes milliseconds instead. The command has one tempo for the whole file and does not read a song's tempo map. Nobody has judged the defaults by ear. Songs [can use it](#effects-in-songs-p43-headless).

### Chorus, phaser and tremolo (P4.3, headless)

`Modulation` in `tonewood-dsp` is one effect with three kinds, each moved by a slow wave. Off or at a blend of 0 the audio stays bit for bit as it was. Changing the kind fades through the direct sound.

- **Chorus:** a second voice 4 to 12 ms late, whose pitch drifts by at most 25 cents, or up to 90 for a moment after a sudden change of rate. The direct sound is not delayed.
- **Phaser:** two notches that sweep up to two octaves to either side of the middle. Feedback sharpens what is between them. No steady tone gets louder than it was.
- **Tremolo:** turns the part down and back, to silence at full depth and never above its own level, with a wave from round to nearly on and off.
- **Rate:** 0.05 to 12 waves a second, or one per note, straight, dotted or triplet. With a note, the wave is at its top on the beat and stays there when the tempo changes.
- **Width** sets the right side's wave apart from the left's. At full width a tremolo moves from side to side.

```bash
# Tremolo in eighths on an electric guitar at 96 BPM
cargo run -p daw-cli -- modulate --kind tremolo --input guitar.wav \
  --output test-renders/guitar-tremolo.wav --note 1/8 --bpm 96 --depth 0.6
```

The command takes the start of the file as a beat, has one tempo for the whole file and does not read a song's tempo map. The slowest note is a dotted half; anything slower has to be set in Hz. The chorus's second voice loses some of the highest treble. Nobody has judged the defaults by ear. In [songs](#effects-in-songs-p43-headless), all three follow the tempo map.

### The strobe tuner (P4.3, headless)

`Tuner` in `tonewood-dsp` listens to one string or voice and gives the nearest note from B0 to G6, how many cents off it is, and where a strobe stands: still in tune, turning forwards if the string is sharp and backwards if it is flat. It updates 40 times a second and shows a new note about 125 ms after it starts. A4 can be set from 400 to 480 Hz.

On steady test tones it is within 0.1 cents, or 0.2 on the lowest bass notes if their fundamental is very weak, and within 1 cent with noise 30 dB below the note. The fundamental may be weak up to C#5; a higher note without a clear one can show as nothing or as its octave. It tunes the fundamental, not the partials, which are a little sharp on a real string. Silence and noise show no note. It is for one string at a time: two notes that ring together, such as a fifth or a third, can read as one lower note. It allocates nothing after it is made.

```bash
# Each note in a recording, and how far off it is
cargo run -p daw-cli -- tune --input open-strings.wav --a4 440
```

It has only heard synthetic tones, never a real instrument. It knows equal temperament and no particular tunings: for Open G, look for D G D G B D. **Nothing shows it or feeds it live audio yet**; an analysis is too much work for one small block on the audio thread, so that needs a tap like the spectrum's.

### Gain, trim and polarity (P4.3, headless)

`Gain` in `tonewood-dsp` turns a part up or down, from -60 to +24 dB, evens out its two sides with a trim of up to 12 dB each, and flips the polarity of either side. Flipping helps when two microphones on one instrument, such as the top and bottom of a snare, partly cancel each other.

It adds no latency. At 0 dB, or switched off, the audio stays bit for bit as it was, and a side that is only flipped is its exact negative. Settings can change at any time without clicks and with the same result at any block size; a side that is flipped while it plays dips through silence for a few milliseconds.

```bash
# The bottom microphone of a snare, flipped and 3 dB down
cargo run -p daw-cli -- gain --input snare-bottom.wav \
  --output test-renders/snare-bottom-flipped.wav --gain -3 --invert both
```

It flips polarity only: it does not shift a microphone in time or turn its phase by part of a cycle. There is no limiter in it. It can be used in [songs](#effects-in-songs-p43-headless).

### The streaming multi-sampler (P3.5, headless)

`tonewood-sampler` plays SFZ instruments, and plain folders of WAV files, from disk. The first 8192 frames of every sample stay in memory (fewer if all of them together would take more than 512 MB), and a disk thread reads the rest while it plays, with at most 64 files open. `Sampler`, the audio thread's half, takes MIDI and never allocates, locks or touches a file.

- **SFZ:** `<control>`, `<global>`, `<master>`, `<group>` and `<region>`, `#include`, `#define` and `default_path`; key, velocity, controller and random ranges, round robins, key switches; `trigger` (attack, release, release_key, first, legato) and `on_loccN`; choke groups; loops, `offset` and `end`; the amplitude envelope; tuning, volume, pan, velocity curves, crossfades, and controllers for volume, amplitude, pan and tuning; the sustain pedal, `rt_decay` and `delay`. Anything else, filters, LFOs and effects among them, is left out and listed when the instrument loads.
- **Folders:** names such as `Piano_C#4_v3_rr2.wav` give the key, layer and round robin; names that call middle C something other than C4 are put right by how the samples sound. Without names, the tuner finds the pitch. Drums become pads from key 36 on.
- **Pitch:** a 48-point windowed sinc, longer for faster samples so that nothing folds back. A 1 kHz tone at 44.1 kHz stays within -85 dB of a perfect sine from an octave down to an octave up. At its own pitch and rate a sample comes out bit for bit. The top is four octaves up.
- **Voices:** 64 by default. One more fades out the quietest in 6 ms, first of all those whose key is up.
- **Files are not trusted:** nothing outside the instrument's folder is opened, by name or by link (`--root` allows more), and every size is checked first. A missing or broken sample is listed and the rest still plays. If the disk is late there is silence, which is counted, and the voice stays in time.

```bash
# What an instrument has, and what of it is not supported
cargo run --release -p daw-cli -- sampler --instrument "Kits/Studio/kit.sfz"

# A chord held by the pedal, and a harder note after it
cargo run --release -p daw-cli -- sampler --instrument "Pianos/Upright" --output test-renders/piano.wav \
  --notes C3@0+0.5,E3@0+0.5,G3@0+0.5,C5@1+1:120 --pedal 0.2-3 --duration-secs 6

# Memory and CPU of a large made-up instrument, with a disk thread in real time
cargo run --release -p daw-cli -- sampler-bench --samples 704 --voices 64
```

It also plays [in songs and from a keyboard](#notes-and-instruments-in-songs-p34-headless). **Not done:** drum pads and any UI; SoundFont (SF2, SF3), AIFF, FLAC and Ogg samples; samples with more than two channels; choking a cymbal by aftertouch. **No instruments come with it.** It has only played samples made in its own tests, never a real library, and nobody has listened to it.

### Loudness, true peak and the limiter (P6.2, headless)

`LoudnessMeter` in `tonewood-dsp` measures integrated, short-term and momentary loudness to ITU-R BS.1770-4, and true peak, at every supported rate and without touching the heap while it runs. `project render` and `export` print them for the samples as written to the file. It is checked against the synthetic test signals of EBU Tech 3341, not the recorded ones, and only measures stereo. Nothing displays it live yet.

`TruePeakLimiter` keeps a stereo mix under a true-peak ceiling. It looks ahead by 5 to 9 ms, depending on the sample rate, turns both sides down alike, and passes anything under the ceiling bit for bit. `project render` applies it when asked, and takes its delay out again:

```bash
# 4 dB louder, never above -1 dBTP
cargo run -p daw-cli -- project render "River.songproj" --out test-renders/river-loud.wav --gain-db 4 --limit -1
```

It is not part of live playback or the song file yet, and nobody has judged it by ear.

### The master chain (P6.2, headless)

`MasterChain` in `tonewood-dsp` runs, in this order, the channel EQ (mid/side per band), a low-end mono-maker, multiband dynamics, the Bus Glue compressor, a stereo imager and the true-peak limiter. All but the limiter are off until asked for, and only the limiter adds latency (5 to 9 ms).

```bash
cargo run -p daw-cli -- master --input mix.wav --output test-renders/master.wav \
  --mono-below 120 --width 1.2 --multiband 4 --band 1:-24:3 --glue -18
```

It prints integrated loudness, true peak and phase correlation before and after. The ceiling is -1 dBTP unless a lower one is given; `--no-limiter` leaves it out. The command also measures its result, and would turn the whole file down, and say so, if a peak had got past the limiter.

- **Mono-maker:** a 12 dB per octave high-pass on the side signal, so the lows are turned down on a slope, not cut off: 3 dB at the set frequency, 24 dB two octaves under. It is minimum phase, not linear phase: the side's timing shifts against the middle's, by 90 degrees at the frequency and 8 at ten times it. A mono file passes bit for bit.
- **Multiband:** three or four bands, Linkwitz-Riley crossovers at 24 dB per octave with all-pass compensation, each band a VCA compressor with linked sides. With nothing turned down the level is flat (within 0.001 dB), but the phase is not the input's. Off, it is bit for bit; switching it on or off may dip briefly near a crossover, as the two signals are not in step there.
- **Imager:** width 0 (mono) to 2, 1 being bit for bit. The mono sum does not change.
- **Correlation:** `CorrelationMeter`, +1 to -1 with a 300 ms time constant, 0 while either side is silent. The command prints the figure for the whole file and the lowest moment.

Still open in `[P6.2]`: the linear-phase EQ, the loudness-matched reference A/B deck, saving the chain in the song file, running it in live playback or `project render` (which only has the limiter), and any UI. Nobody has listened to it.

### Tonewheel organ and rotary speaker (P3.4, headless)

`Organ` in `tonewood-dsp` models a tonewheel organ. 91 sine wheels, at the pitches the instrument's gears give, turn all the time, and keys only close contacts to them, so every key down costs about what one does.

- **Manuals and pedals:** two manuals of 61 keys with nine drawbars each, and 25 pedals with two (16' and 8'). Drawbars go from 0, silent, to 8 in 3 dB steps. Pitches past either end of a manual fold back by an octave.
- **Key click:** the contacts under a key close and open up to 4 ms apart, the same way every time. `click` sets how sharp their edges are.
- **Percussion:** 2nd or 3rd harmonic on the upper manual, normal or 6 dB softer, falling 60 dB in 1 or 4 seconds. It strikes again only once every upper key is up, and silences the 1' drawbar.
- **Vibrato and chorus:** V1 to V3 and C1 to C3, at 6.87 turns of the scanner a second.
- **Drive:** the tube curve of the saturation. The output is 31 frames late, with drive or without. At full drive, what comes back as wrong notes from the top wheel is more than 120 dB below it. The edges of the key click are not band-limited.

`RotarySpeaker` splits at 800 Hz into a turning horn and drum, heard by two microphones 90 degrees apart, with Doppler, level and tone changing as they turn. Slow, fast and brake; the drum takes about five times as long as the horn to change speed. Switched off, the audio stays bit for bit as it was.

```bash
# A chord with percussion, the speaker going from slow to fast after 2 seconds
cargo run --release -p daw-cli -- organ --output test-renders/organ.wav --notes C3,E3,G3 \
  --drawbars 888000000 --percussion 2nd --vibrato c3 --rotary slow --rotary-change fast@2

# A recording through the rotary speaker
cargo run --release -p daw-cli -- rotary --input guitar.wav --output test-renders/guitar-rotary.wav --speed fast
```

Songs [can use it](#notes-and-instruments-in-songs-p34-headless), with the pedal or mod wheel for the rotor speed. **Not done:** reading MIDI files, controller knobs.

**Simpler than the instrument:** pure, equally loud wheels with no leakage or crosstalk; one wheel for each pedal drawbar; vibrato for the whole organ rather than per manual; percussion leaves the drawbars' volume alone; no cabinet or amplifier in the speaker. Speeds, inertia, decay times, vibrato depths and levels are chosen, not measured from an organ or a speaker, and nobody has listened to any of it.

### Electric piano and synth (P3.4, headless)

Both are played with the same events (`KeyEvent`: notes with a velocity, the sustain pedal, all off) and can run on the audio thread.

`ElectricPiano` models struck tines (Rhodes character) or reeds (Wurlitzer character). Each key has a bar of its own that swings in three modes past its pickup.

- **Velocity:** a soft hammer touches longer and leaves the upper modes alone, and a hard blow swings the bar further past the pickup, which bends the signal. C3's overtones go from 29 dB below the note to as loud as it on the tines, and from 22 to 5 dB below on the reeds.
- **Polyphony:** every key at once, 73 tines or 64 reeds, so no note is ever cut off. A key struck again strikes a bar that may still be moving.
- **Dampers and pedal:** notes ring until key and pedal are up. The pedal is up or down, with no half-way.
- **Settings:** `bark` (how near the pickup is), `bell` (the upper modes), and a tremolo that goes up and down or from side to side.
- The output is 15 frames late. What comes back as wrong notes from above half the sample rate is more than 120 dB down.

`Synth` has 16 voices, each with two wavetable oscillators and up to five detuned copies, a filter (24 or 12 dB low pass, band pass, high pass), an envelope each for level and filter, and one LFO for pitch, cutoff and wave.

- **Waves:** four sets of four shapes to blend between: analog (sine, triangle, saw, square), pulse widths, vowel-like and glassy. All are worked out in code, in versions with fewer overtones for higher notes. The wrong notes measured are at least 65 dB down at C1, the worst, and less the higher the note.
- **More than 16 notes:** the quietest note that was let go makes room, or else the oldest. It fades out first, so the new one starts 3 ms late.
- **Settings** glide while notes sound, except wave, semitones, unison, width and filter kind, which are for the next notes.

```bash
# Chords on the tines, hit hard, with the pedal and a stereo tremolo
cargo run --release -p daw-cli -- electric-piano --output test-renders/tines.wav \
  --chords C,Am7,Fmaj7,G --velocity 115 --pedal 0-3.9,4-7.9 --tremolo 0.4

# Single notes: name, velocity, start and length
cargo run --release -p daw-cli -- electric-piano --output test-renders/reed.wav --kind reed \
  --notes C3:110,G3:60@0.5+0.4,E4:90@1

cargo run --release -p daw-cli -- synth --output test-renders/pad.wav --preset pad --chords C,Am7,Fmaj7,G
```

**Cost:** `verify` measures it. On a shared Linux VM, all 73 tines ringing took about 5% of one core, and so did 16 synth voices with five copies each.

Songs [can use both](#notes-and-instruments-in-songs-p34-headless). **Not done:** playing from a MIDI file. There is no pitch bend, mod wheel or glide between notes in the synth, and no volume control in either, so many hard notes can go over 0 dBFS.

**Simpler than the instruments:** one pickup curve for tines and reeds, no tone bar beating against the tine, no hammer or damper noise, no amplifier or speaker (put `amp` after it for that). Decay times, hammer times, levels and presets are chosen, not measured, and nobody has listened to any of it.

---

### Export formats and stems (P6.2, headless)

`project render` writes the song, and `export` a finished WAV, as WAV (16, 24-bit or float), AIFF or FLAC (16 or 24-bit), at 44.1, 48, 88.2 or 96 kHz. The name of `--out` picks the kind. `--cd` is 44.1 kHz, 16-bit stereo, WAV or AIFF.

```bash
cargo run --release -p daw-cli -- project render "River.songproj" --out river.wav --cd --limit -1
cargo run --release -p daw-cli -- export mix.wav --out mix.flac --sample-rate 48000 --bit-depth 24
# One file per Band Part, into a folder
cargo run --release -p daw-cli -- project render "River.songproj" --out stems --stems --format wav
```

The order is: gain, sample-rate conversion, limiter, song fade-out, dither. The limiter works at the file's rate, so conversion cannot push peaks past its ceiling. Without `--limit` it can; samples that no longer fit are counted and the true peak of the file is printed.

Conversion is a linear-phase sinc: flat to 20 kHz (at 44.1), about 140 dB down from half the lower rate on, and in time with the source. It rings a little on both sides of sharp edges. 16-bit files get TPDF dither unless `--dither shaped` (44.1 and 48 kHz only) or `none` says otherwise; 24-bit files are only rounded unless dither is asked for. Exact digital silence stays zeros after 64 samples. The same `--seed` gives the same file.

Stems are all the same length and start together. Each is one part's sound, with its effects, and its share of the studio room, with room still made for other parts, mute and solo applied, and the fade-out. Without a limiter they add up to the mix (to rounding in 32-bit float; each 16-bit stem adds its own dither noise), so `--limit` is refused with `--stems`. Parts with no clips get no file.

FLAC is Tonewood's own small encoder, without linear prediction: a few percent larger than `flac -8`. ALAC, AAC, MP3, MIDI and DAWproject export are still to come, the app has no export button, and nobody has compared the dithers or the converter by ear.

---

## Repository Guide

| File | Purpose |
| --- | --- |
| [`Cargo.toml`](Cargo.toml) | Root Rust workspace (`tonewood-dsp`, `tonewood-kernel`, `tonewood-ffi`, `tonewood-macos`, `tonewood-project`, `tonewood-playback`, `tonewood-sampler`, `daw-cli`) |
| [`docs/SPECIFICATION.md`](docs/SPECIFICATION.md) | Complete Product & Engineering Requirements Specification |
| [`docs/ROADMAP.md`](docs/ROADMAP.md) | Performance budgets, hardware rig, and 8-Phase Milestone matrix |
| [`daw_prototype.html`](daw_prototype.html) | Self-contained interactive 4-Lens & 6-Band-Part UI reference blueprint (open directly in any browser) |
| [`.antigravity/rules.md`](.antigravity/rules.md) | Mandatory RTSan, `daw-cli`, DSP null/PDC/LUFS, and UI anti-clutter verification rules |
| [`AGENTS.md`](AGENTS.md) | Auto-discovered workspace rules & GitHub Issue coordination guide for Antigravity |
| [`LICENSE`](LICENSE) | MIT License |

## Roadmap & Issue Tracking

Active engineering tasks are organized into 8 Phase Milestones (`Phase 1` through `Phase 8`) on GitHub:
- **[Milestones & Phase Overview](https://github.com/houlette/tonewood/milestones)**
- **[All Open Issues](https://github.com/houlette/tonewood/issues)**

## License

Released under the [MIT License](LICENSE). Copyright (c) 2026 Ryan Houlette.
