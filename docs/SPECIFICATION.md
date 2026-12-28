# Tonewood — Product & Engineering Requirements Specification

This is a specification for **Tonewood**, a digital audio workstation (DAW) for recording music in the spirit of Cubase, Ableton, and Logic, re-envisioned for musicians rather than studio engineers. Rather than blindly copying generations of conventions stemming from physical analog audio gear, this application must be intuitive and fast to use while remaining full-featured. The UX must focus on helping the musician accomplish the musical goal in mind. Its primary musical sweet spot is solo folk-rock and Americana production (in the spirit of Toad the Wet Sprocket and Hiss Golden Messenger)—rich multi-part vocal harmonies, layered acoustic and electric guitars, bass, live V-Drums, piano, Wurlitzer, and Hammond B3 organ—built from the ground up to eliminate the clunky spreadsheet sprawl and 1970s patchbay routing mindset of mainstream DAWs.

## 1. UI Architecture, Workflow Lenses & Hard Anti-Clutter Rules

### 1.1 Band Parts Instead of a 36-Row Track Spreadsheet

* Rather than exposing 30–40 thin engineering channels on the primary timeline, organize songs around **6–8 Musical Band Part Containers** (Vocals, Acoustic Guitars, Electric Guitars, Keys/Organ, Bass, Drums) that keep internal sub-layers encapsulated until expanded inline:
    * **First-Class Vocal Stack Part:** Single timeline container housing expandable sub-lanes (Lead, Double, High/Mid/Low Harmonies) with automatic L/R panning on doubles, smart cue-ducking while tracking harmonies, and a **Tighten Consonants & Releases to Lead (0–100%)** slider that aligns plosive/sibilant starts and phrase endings without flattening natural pitch or vibrato.
    * **Unified Multi-Source Instrument Tracks:** Multi-mic or DI+Amp captures (e.g., Acoustic Guitar Neck + Body mics, or Bass/Electric Clean DI + Amp) live inside a **single timeline track** with a continuous source blend slider (Neck <-> Body or DI <-> Amp) and automatic phase-coherence verification, plus persistent header metadata badges for **Tuning, Capo, Pickup, and Mic placement** (e.g., "Open G · Capo 2 · Neck+Body").

### 1.2 Four Focused Single-Keystroke Lenses (Cmd+1 to Cmd+4)

* Eliminate all-at-once cockpit clutter by presenting four task-specific views over the single project:
1. **Write (Cmd+1 — Songbook View):** Front-and-center Song Sections (Intro, Verse, Chorus, Bridge), whole-song Chord & Lyric sheet (bar-locked underneath, bar numbers hidden by default), Capo transposition helper, an Ideas Scratchpad drawer for orphan riffs and lyric variants, non-linear **Section Jam Variations** (loop and audition Verse Groove B against Chorus Chords A without committing to timeline bars), and a **Chord-Aware Scratch Bandmate** (instant disposable brush-drum or bass accompaniment following the Chord Track so guitars aren't tracked to a sterile click).
2. **Track (Cmd+2 — 8-Foot Across-the-Room Performer View):** High-contrast large-type Lyric & Chord Teleprompter with each chord over the word it changes on (capo shapes, not concert chords) and the next phrase smaller beneath. Input level is live as bars at the sides whenever Track is up (ready, playing, count-in and recording), so gain can be set before a take: "Level good", "Too loud" (the bars turn amber) or "No signal". Checking it needs no arming and never looks like recording. While recording, a solid red band says "Recording" with the bar and take numbers, and the screen says when the speakers are off because a mic is live. Record arms what it needs or says why it cannot. After a take: play it, keep it (the default), or try again, with undo. Readable from 8 feet, behind the Roland TD-27KV drum kit or standing with an acoustic guitar (text read while playing subtends at least 20 arcminutes; nothing needed from there is under 10), with zero small mixer widgets.
3. **Sculpt (Cmd+3 — Context-Morphing Split View):** Compact 6-Part Song Timeline across the upper pane; the lower precision editor morphs automatically to the selected part (Swipe-to-Comp + Surgical Note Pitch Blobs for Vocals, Named Kit Groove Grid + CC4 Hi-Hat lane for V-Drums, Sustain-Tail Piano Roll + B3 Drawbars for Keys, or Transient Warp & Pocket Lock for Guitars/Bass). The Tone Strip is pinned to the bottom, always visible, and folds to one line; the timeline scrolls inside its own area above it, and the window itself never scrolls.
4. **Stage & Master (Cmd+4 — 2D Spatial Soundstage & Reference Bar):** Interactive **2D Soundstage Canvas** (drag Band Parts Left/Right for stereo pan and Front/Back for shared Studio Room depth and early reflections) paired with clean Band Part faders, ITU-R BS.1770-4 LUFS/True-Peak meters, and an auto-LUFS-matched Reference Track A/B switcher.

### 1.3 Hard Anti-Clutter UI Bans (Mandatory Constraints for Antigravity)

* **Red Means Recording:** Red is used for recording and nothing else: not clip lights, meters, destructive actions, badges, or part colours. Warnings are amber and always carry words; no meaning is carried by colour alone.
* **Mute, Solo & Level Live in the Part Header:** Each Band Part has them in its own header, shown on hover, keyboard focus, or selection. A muted or soloed part stays visibly so when not hovered. They are never a toolbar tool.
* **Musician's Words on the Main Surfaces:** e.g. "Speakers off, mic is live", "Keep what I just played", "Headphone reverb", "Tone", "Arrangements" and "Mixes" (the UI never calls either one a "Snapshot"). Engineering names in this document are not UI labels.
* **Ban Floating Plugin Windows:** All built-in tone/FX processors render inline inside a single docked bottom **Tone Strip** using clean vector controls (zero skeuomorphic 3D knobs). Third-party AU/CLAP/VST3 plugin GUIs open inside a single anchored popover frame that auto-dismisses on click-away.
* **Ban Multi-Tool Cursor Palettes:** Zero pointer/scissors/fade/mute toolbars. Use **one smart context-aware cursor** (hover corners to fade, drag center line for pre-FX clip gain, drag edges to trim/split) paired with a **Cmd+K Musical Command Palette**.
* **Ban User-Visible Patchbays, Numbered Buses & Aux Sends:** Never expose Bus 1–32, Aux Return tracks, pre/post-fader send slots, or sidechain key-bus dropdowns in the user workflow.
* **Explicit Anti-Bloat Feature Exclusions:** Permanently exclude Dolby Atmos / surround panning, engraved orchestral score notation, Max-for-Live style visual DSP patching environments, SMPTE film/video post-production scoring, and multi-laptop LAN jam streaming (Link Audio) to protect stereo singer-songwriter simplicity.

## 2. Target Platform, Studio Rig & Performance Budgets

### 2.1 Host Hardware & Locked Technology Stack

* **Target Screen:** 15-inch MacBook Air at default scaling (1710 x 1112 points, about 133 points per inch); layouts are designed for a 1710 x 1040 window and must still work at 1470 x 890 and 1280 x 720. Across-the-room text sizes are computed for this screen at 8 feet.
* **Target Hardware:** Mac with **M5 Apple Silicon** and **24 GB unified memory**, running current macOS (arm64 native binary).
* **Locked Architecture for Peak Apple Silicon Performance:**
    * **Real-Time Audio & DSP Kernel: Rust** (arm64 native with NEON SIMD and Apple Accelerate vDSP FFI, joined to macOS AudioWorkgroup real-time P-core scheduling). Rust eliminates garbage collection and prevents accidental Swift ARC reference-counting locks, heap allocations, or data races on the CoreAudio callback thread.
    * **Native macOS UI & Graphics Layer: SwiftUI** (application chrome, inspectors, browsers) + **AppKit & Metal (CAMetalLayer)** (120 Hz ProMotion timeline, zero-copy unified-memory waveform rendering, real-time FFT spectrum overlays, and native XPC hosting of Cocoa AUv2/AUv3 plugin windows without framebuffer copying), bridged to the Rust engine via a lock-free C ABI.
* **Track & Stream Capacity (No Hardcoded Limit):** No software cap on Band Parts, sub-lanes, or comp takes; dynamic lock-free RCU/pointer-swapped Rust DAG must sustain **128+ simultaneous active 48 kHz / 32-bit float audio/instrument streams** (with built-in channel EQ and dynamics) at a **64-sample buffer (<= 5.0 ms round-trip latency)** under **< 40%** M5 CPU utilization using multi-core AudioWorkgroup parallel graph scheduling.
* **24 GB Unified Memory Budget:** Core DAW memory footprint (excluding third-party plugins) must stay under **1.5 GB resident RAM** on a **128-stream project** via:
    * **Direct-from-Disk Streaming:** Pre-cache only the first 64–128 KB transient header of each audio clip or sample voice in RAM, streaming tails asynchronously from SSD over lock-free ring buffers.
    * **One-Click Track Freeze & Bounce-in-Place:** Render heavy virtual instruments and FX chains to temporary 32-bit float stems with instant unfreeze.

### 2.2 Reference Hardware Peripherals (First-Class Validation Targets)

| Peripheral | Connection & Protocol | DAW Integration Requirements |
| ----- | ----- | ----- |
| **MOTU UltraLite-mk3 Hybrid** | USB 2.0 CoreAudio (10-in / 14-out) + 5-pin DIN MIDI I/O | Simultaneous multi-channel capture across Mic/Instrument preamps, TRS line inputs, and S/PDIF; persistent user-named I/O aliases; independent Mains vs. Headphone cue outputs; seamless toggle between MOTU CueMix hardware direct monitoring and low-latency software monitoring. |
| **Roland TD-27KV V-Drums** | USB MIDI (GENERIC) or 28-ch USB Audio + MIDI (VENDOR driver) + Analog Outs | Built-in **Roland TD-27KV Profile** supporting full V-Drums MIDI articulations (CC4 continuous hi-hat openness, CC16 positional snare sensing, distinct head/rim/cross-stick notes, ride bow/bell/edge, polyphonic aftertouch cymbal choke) plus a 28-channel USB VENDOR audio stem recording template. |
| **Yamaha P-60 Keyboard** | 5-pin DIN MIDI Out (via MOTU MIDI In) + Stereo TRS Line Audio (via MOTU) | Dedicated **External Hardware Instrument** track mode combining MIDI capture/editing with stereo analog audio return, automatic MIDI-to-audio latency offset compensation, graded-hammer velocity curve calibration, and CC64 sustain pedal support. |
| **M-Audio Oxygen 25** | Class-Compliant USB MIDI (25 keys, 8 knobs, transport buttons) | Plug-and-play transport auto-mapping (Play, Stop, Record, Loop, Retake) and one-click MIDI Learn binding of the 8 rotary knobs to active track macros, EQ bands, synth filters, or organ drawbars. |

### 2.3 Multi-Device CoreAudio Aggregation & Latency Budgets

* **Automatic Dual-Interface Aggregation:** Because capturing 28-channel USB audio from the Roland TD-27KV while monitoring through the MOTU UltraLite-mk3 Hybrid spans two USB clock domains, the DAW must programmatically manage a CoreAudio Aggregate Device (AudioHardwareCreateAggregateDevice with drift compensation) or offer one-click Studio Setup switching ("TD-27 MIDI + MOTU Audio" vs. "TD-27 28-Ch Stems + MOTU Aggregate").
* **Latency Targets:** <= 5.0 ms round-trip monitoring latency at 48 kHz / 64-sample buffer, stable 32-sample virtual instrument drumming/keyboard response, and a **Low-Latency Record Mode** that temporarily bypasses high-lookahead mastering/linear-phase plugins on armed signal paths.
* **Monitor Feedback Safety Latch & Performer Headphone Cue:** Automatically mute MOTU UltraLite-mk3 main speaker outputs whenever a live microphone input is record-armed (routing playback strictly to headphones to prevent feedback), and provide a single **"More Me <-> More Band"** headphone cue tilt slider plus zero-latency headphone-only **Comfort Reverb** (unprinted to disk).

## 3. Audio Engine & Signal Quality

* **Internal Signal Path: 32-bit floating-point** per-track processing and effects chains with **64-bit double-precision summing** on group and master mix buses.
* **Sample Rates & Recording Format:** Support 44.1, 48, 88.2, and 96 kHz. Record disk files as uncompressed **24-bit PCM or 32-bit float Broadcast WAV (.wav / BWF)** with embedded timeline timestamps so unexpectedly loud vocal or drum hits never digitally clip during tracking.
* **Stereo Master & CD-Quality Export:**
    * **Red Book CD Standard (44.1 kHz / 16-bit PCM stereo WAV/AIFF)** with selectable TPDF and noise-shaped dithering applied strictly at final export.
    * **Lossless & Streaming Formats:** 24-bit WAV, FLAC, ALAC, 320 kbps AAC / MP3, and batch multi-track stem bounce.
* **Plugin Delay Compensation (PDC):** Automatic sample-accurate latency compensation across all serial inserts, parallel splits, sidechains, and buses.
* **Real-Time Thread Invariants:** Zero heap allocations (malloc/free), zero mutex locks, zero file/network I/O, and zero Swift/Objective-C runtime calls on the CoreAudio render callback thread; all cross-thread state updates use pre-allocated lock-free ring buffers and smoothed atomics.

### 3.4 Zero-Patchbay Declarative Signal Architecture (Intent -> Compiled Rust DAG)

* **Compiler Mental Model:** The UI expresses **declarative musical intent**; the Rust engine automatically compiles and maintains the underlying real-time DSP Directed Acyclic Graph (submix nodes, shared convolution/algorithmic reverb instances, phase-compensated parallel splits, and frequency-targeted sidechain edges) with full Plugin Delay Compensation.
* **Five Declarative Replacements for Patchbay Plumbing:**
1. **Shared Acoustic Space (Studio Room + Distance):** Replaces Aux Sends and Reverb Return Buses. A song-level Studio Room selector (e.g., Wood Barn Studio, Tight 70s Dry Booth, Warm Vocal Plate) pairs with per-part **Distance (Front <-> Back)** and **Space** controls, automatically pre-filtering mud (< 180 Hz) and sibilance on the room feed.
2. **Hierarchical Band Part Submixes:** Replaces Submix Buses and Output Routing dropdowns. Every Band Part container automatically sums its sub-lanes (Sub-Lanes -> Band Part -> Master); shaping the parent header shapes the group ensemble, while selecting a sub-lane shapes that individual layer.
3. **Universal Inline Parallel Blend % + Auto-Gain Match:** Replaces Pre-Fader Crush/Parallel Buses. Every built-in tone module and third-party plugin slot includes a native phase-aligned wet/dry **Blend %** and loudness-compensated output trim.
4. **Declarative "+ Make Room For..." Dynamic Clarity:** Replaces Sidechain Key Buses. Selecting **+ Make Room For: Lead Vocal (0–60%)** on Acoustic Guitars or Hammond B3 wires an automatic zero-latency dynamic EQ carve in the 1–3.5 kHz vocal presence band only when the vocal sings; selecting **+ Make Room For: Kick** on Bass dynamically clears 50–110 Hz on kick transients.
5. **Auto-Populated Multi-Out Sub-Lanes:** Multi-output drum instruments and 28-channel TD-27KV stems populate directly as sub-lanes inside the Drums Part with zero manual Aux 1–16 patching.
* **Cumulative Tone X-Ray & Two-Tier Transparent Tone Cards:**
    * **Tone X-Ray:** Selecting any layer or part displays a 3-stage breadcrumb (This Layer -> Band Part -> Master Room & Glue) and overlays all active tone/EQ curves onto **one color-coded spectrum graph** so there is never mystery about which stage is shaping the sound.
    * **Two-Tier Controls:** Tier 1 exposes role-specific **Musical Goal sliders** (e.g., Body, Pick Detail, Strum Glue, Tape Warmth) that transparently drive and link live to Tier 2's **12-Band Surgical Dynamic FFT Parametric EQ**, avoiding black-box "one-knob" limitations. Include a **Low-Mid Warmth Collision Detector (150–350 Hz)** with one-click complementary pocket carving when layered guitars and keys mask each other.

## 4. Songwriting, Capture & Arrangement UX

* **Song Sections & Arrangement Snapshots:** Timeline header for named Song Sections (Intro, Verse, Chorus, Bridge, Outro) allowing whole-section reorder/duplication across all tracks, plus lightweight **Arrangement Snapshots** (compare Arrangement A vs. B without duplicating project files).
* **Chord Track, Lyric Lane & Scratchpad:** Bar-synced Chord and Lyric lanes (with large across-the-room "Teleprompter View" while tracking), a dockable **Ideas Scratchpad** for parking alternate riffs, beats, or vocal takes off the main grid, **Audio-to-Chord Detection** (auto-populating the Chord Track from a recorded acoustic guitar or piano pass), and **Hum/Audio-to-MIDI Transcription** (converting a sung or single-note melody into MIDI for Hammond B3 or keys).
* **Retrospective Capture ("Always Listening"):** Continuous 120-second circular buffer for incoming MIDI and armed audio inputs while stopped or playing so unrecorded musical sparks can be dropped onto the timeline retroactively.
* **One-Button "Retake" & Swipe-to-Comp Loop Lanes:** Single MIDI/pedal command to abort a flawed take, roll back with a configurable count-in, and re-record; looped recording stacks takes into collapsible lanes where dragging across phrases builds a phase-safe crossfaded master comp; includes **Hands-Free Auto-Punch with Pre/Post-Roll** (select any bar range, play along during 1–4 bars of pre-roll to match picking dynamics, punch record automatically with phase-safe equal-power crossfades, and continue smoothly through post-roll).
* **Flexible Tempo & Click:** Independent headphone click routing, Tap Tempo, variable tempo/time-signature maps, **Bezier Tempo Curves & Odd Pickup Bars** (chorus tempo lifts, gradual ending ritardandos, and single 2/4 or 6/4 turnaround bars without breaking downstream section alignment), **Spoken/Chime Headphone Section Cues** ("Bridge — 2, 3, 4"), **Live Drum Tempo Following** (real-time beat tracking that locks DAW tempo and time-synced FX dynamically to live Roland TD-27KV drumming), and **Free-Time Tempo Mapping** (record an un-clicked acoustic guitar or piano guide track first, then snap or detect the bar grid to match human feel).

## 5. Virtual Instruments, Sample Support & Manual Editors

### 5.1 Dedicated Drum Editor

* **Acoustic Kit & Groove View:** Named drum-piece rows (never raw piano note names), visual glyphs for articulations (rimshot, cross-stick, bow/bell/edge, choke), dedicated lanes for **Hi-Hat Openness (CC4)** and **Snare Position (CC16)**, flam/roll tools, and percentage-based Swing & Humanize.
* **Pattern Step Sequencer:** Fast 16/32/64-step beat sketcher with per-step velocity accents and probability for laying down quick songwriting grooves before tracking live V-Drums.
* **Drum Map Translation:** Native bidirectional mapping between Roland TD-27KV, General MIDI, and major third-party drum libraries.

### 5.2 Keyboard / Melodic MIDI Editor

* Piano roll with Chord/Scale highlighting, **visual Sustain Pedal (CC64) note-hold tails** (showing true sustained duration from the Yamaha P-60 rather than short staccato blocks), velocity curve shaping, strum/humanize, and left/right-hand split.

### 5.3 Built-In Digital Instruments & Legacy Sample Formats

* **Modeled Tonewheel Organ + Rotary Leslie Speaker:** Zero-sample DSP physical/additive Hammond B3 model (9 upper/lower/pedal drawbars, key-click, harmonic percussion, chorus/vibrato scanner, tube preamp drive) paired with a dual-rotor **Leslie Cabinet Simulation** (independent horn/drum inertia, Doppler modulation, Slow/Chorale, Fast/Tremolo, and Brake states controllable via sustain pedal, mod wheel, or Oxygen 25 knobs).
* **Polyphonic Virtual Analog / Wavetable Synth & Modeled Electric Piano:** Built-in low-CPU subtractive/wavetable synth plus modeled Tine/Reed electric piano (Rhodes/Wurlitzer character).
* **Streaming Multi-Sampler & Legacy Sample Archive Support:**
    * Native streaming playback of **SFZ (.sfz)**, **SoundFont 2/3 (.sf2 / .sf3)**, and **raw .wav / .aiff one-shot or multi-sample folders** (with automatic root-pitch detection and drag-and-drop drum-pad or keyzone mapping for recovered legacy sample archives).
    * Bundle a curated, royalty-free open-source **SFZ Acoustic Drum Kit and Grand/Upright Piano starter pack** so the DAW is immediately playable out of the box.
    * **Local Audio-Embedding "Find Similar" Sample Search:** Click any drum hit or sample .wav to surface woodier, dryer, or tonally similar matches across recovered local sample drives without folder diving.

## 6. Effects Chains, Plugin Standards & Built-In Studio FX

### 6.1 Plugin Hosting Standards (Commercial + Open-Source Coverage)

* **Supported Formats (Instruments & Effects):**
1. **Audio Units (AUv2 & AUv3):** Native macOS standard via Apple AudioToolbox.
2. **CLAP:** First-class open-source MIT-licensed standard (covering flagship OSS tools like Surge XT, Airwindows Consolidated, and Chowdhury DSP with clean C-ABI threading and polyphonic modulation).
3. **VST3:** Full cross-platform coverage so Rust nih-plug and indie freeware plugins that omit AU bundles work seamlessly.
* **Crash Isolation & Docked Tone Strip Hosting:** Out-of-process plugin scanning and crash sandboxing; inline Tone Strip hosting and single anchored popovers (no floating windows); native phase-aligned parallel **Blend %** and **Mid/Side** processing compiled automatically into the Rust DSP DAG without manual aux return buses; plus **ARA2 (Audio Random Access v2)** as a Phase 8 (v2) hosting extension for zero-wait waveform sharing with external surgical plugins (e.g., Melodyne Studio, VocAlign).

### 6.2 Flagship Parametric & Dynamic EQ

* Built into every channel: 8–12 bands (Bell, 12–96 dB/oct Low/High Cut, Shelf, Notch, Tilt), optional per-band Dynamic EQ compression/expansion and Mid/Side placement, musical note-frequency readout, Option-drag band solo, and **Dual-Trace Pre/Post FFT Analyzer with Cross-Track Frequency Masking Overlay**.

### 6.3 Built-In Core Effects Library

* **Dynamics:** Multi-character Compressor (VCA, FET, Opto, Bus Glue), Transient Shaper, Drum Gate/Expander, and Split-Band De-Esser.
* **Tone & Amps:** Oversampled Tape/Tube Saturation, Guitar & Bass Amp + .wav Cabinet IR Loader, and **Hardware Re-Amp & External Pedal Loop** (route a Unified Guitar/Bass track's clean recorded DI out a MOTU line output through physical pedals or amps and recapture sample-aligned via automatic hardware latency ping).
* **Space, Time & Utility:** Algorithmic Room/Plate/Hall/Spring Reverb, Zero-Latency Partitioned Convolution Reverb, Tempo-Synced Delay with ducking, Chorus/Phaser/Tremolo, Gain/Phase/Trim utility, and Strobe Chromatic Tuner.

## 7. Non-Destructive Audio Editing, Surgical Pitch Repair & Timing Correction

* **Audio Region Editing:** Sample-accurate split, trim, slip, zero-crossing snap, adjustable equal-power fades/crossfades, polarity invert, strip silence, **pre-FX Clip Gain waveform envelopes** (for riding vocal syllables and breaths visually before compression), and **Paste Bounced Audio (Cmd+Shift+V)** to paste rendered audio variations of any MIDI or FX-processed selection side-by-side in one keystroke without freezing the whole Band Part.
* **Surgical Post-Take Pitch Correction (Offline Note Repair Only — No Live Auto-Tune):**
    * Live real-time "Auto-Tune" input processing is explicitly excluded to keep monitoring simple, natural, and zero-latency.
    * Provide a **non-destructive inline Graphical Note-Blob Pitch Editor** (Flex Pitch / Melodyne workflow) for fixing an occasional off-pitch note or drift in an otherwise great vocal or monophonic take.
    * Use offline lookahead pitch and voicing detection that cleanly separates **pitched vowels from unpitched consonants/sibilants/breaths**, exposing per-note handles for **Pitch Center (semitones/cents)**, **Pitch Drift/Tilt**, **Formant Preservation**, and **Note Transition smoothing**, caching the repaired audio transparently in the background.
* **Timing Correction & Multi-Track Phase Lock:**
    * **Elastic Audio Warp Markers:** High-fidelity transient-preserving time stretching (Signalsmith Stretch / phase-coherent resynthesis) for nudging single-track timing.
    * **Phase-Locked Multi-Track Drum Quantizing:** Edit or tighten multi-channel drum stems (such as 28-channel TD-27 audio stems or multi-mic kits) as a single phase-locked group using Kick/Snare guide transients so overheads and room tracks never comb-filter.
    * **Groove Pocket Tightening & Master Human Pocket Reference:** Continuous 0–100% quantization strength toward either the bar grid or a designated **Master Human Pocket Reference** (such as a live Roland TD-27KV drum take or scratch acoustic guitar pass) so bass, keys, and percussion tighten 40–70% toward organic human swing rather than a rigid mathematical grid.
* **On-Device AI Stem Separation (M5 Neural Engine):** Local offline 4-stem separation (HTDemucs / CoreML) to split single-mic guitar+vocal voice memos, legacy stereo .wav masters, or Reference Deck tracks into isolated Vocal, Guitar/Keys, Bass, and Drum layers.

## 8. Mixing, Mastering & Project Persistence

* **Band Part Console & Declarative Mixing:** Encapsulated Band Part faders with expandable sub-lanes (no manual bus/VCA creation), 2D Soundstage positioning, peak/RMS and gain-reduction history meters, selectable Pan Laws, and song-long mix changes through section adjustments, section-assigned **Mix Snapshots**, and Bezier automation (Section 8.1).
* **Mastering Workspace:** Dedicated master bus chain featuring Mid/Side Linear/Natural-Phase EQ, Low-End Mono-Maker, Bus Glue & Multiband Dynamics, Stereo Imager, and **True-Peak Brickwall Limiter** (ITU-R BS.1770-4 inter-sample peak ceiling lock, e.g., -1.0 dBTP), paired with Integrated/Short-Term/Momentary **LUFS Loudness Metering**, phase correlation meter, and an **Auto-LUFS-Matched Reference Track A/B Deck**. Includes a **Multi-Song EP / Album Sequence Mode (Phase 8 / v2)** to line up multiple finished songs to balance relative song-to-song LUFS loudness (preserving natural dynamic contrast between quiet acoustic ballads and full-band tracks), set track gaps/crossfades, embed ID3/ISRC/artwork metadata, and export a complete EP/album in one pass.
* **Crash-Proof Persistence & Open Interchange:** Atomic disk-journaled edits (zero lost work on power loss or plugin crash) with cross-session Undo history; Git-friendly, versioned .songproj bundle (project.json + non-destructive Audio/ BWF pool) that reserves a place for section adjustments, snapshot assignments, automation curves, and the song fade-out from its first version, and preserves data it does not recognize; Standard MIDI (.mid), multi-track WAV stem, and open **DAWproject (.dawproject)** import/export.

### 8.1 Automation, Section Mixes & Song Fade-Out

Any mix or sound setting can change over the course of a song: a quieter track in the verse, deeper tremolo in the solo, a fade-out at the end.

* **What Can Be Automated:** Every continuous control on a sub-lane, a Band Part, or the master: volume, pan, Distance, Space, Blend %, + Make Room For... amounts, and the parameters of built-in effects, instruments, and hosted plugins (where the plugin exposes them). Switches and choices (e.g., Leslie Slow/Fast, effect bypass, Studio Room) can also change, as steps rather than curves. Monitoring and safety controls (headphone cue, Comfort Reverb, Monitor Feedback Safety Latch) are never automated.
* **Three Ways to Make a Change:**
    1. **Section Adjustment (the default):** Select a Song Section, move any control, and the change applies only there (e.g., Acoustic Guitars -2 dB in Verse 2). With no section selected, a control changes the whole song.
    2. **Section-Assigned Mix Snapshots:** A Mix Snapshot stores the base mix settings of the whole song. Load one to compare or replace the overall mix instantly, or assign it to one or more sections (e.g., "Wide Chorus" on every Chorus). Editing an assigned snapshot updates every section that uses it. Sections without one use the song's base mix. Snapshots store control values, not effect-chain contents or order; a control added after a snapshot was saved uses its base-mix value.
    3. **Bezier Curves:** Draw a curve, or record one by moving a control during playback (Read/Touch/Latch/Write), for detailed rides within or across sections.
* **How They Combine:** One rule applies to every control, so the result is always predictable:
    1. Start from the song's base mix, or the snapshot assigned to the current section.
    2. Where a curve exists for that control, the curve's value replaces it.
    3. Add the section adjustment on top (dB for levels, the control's own units otherwise; for switches and choices it sets the value), then limit the result to the control's range.
    * Pulling a part down in a section therefore always works, even over a drawn curve. Selecting a control shows its current value and which of these is setting it.
* **Transitions:** Section changes ramp smoothly, arriving at the new value on the section's first downbeat. The default ramp is short (50 ms) and can be lengthened to several bars per section. Switches and choices change on the downbeat without clicks, crossfading where the sound would otherwise jump (e.g., Studio Room).
* **Moves with the Music:** Adjustments, snapshot assignments, and curves are stored in musical time, relative to their Song Section. They move when a section is reordered, are copied when it is duplicated (the copy can then be edited independently), and follow tempo changes. Material outside any section is stored relative to the song start. Arrangement Snapshots include their own section adjustments, snapshot assignments, and curves.
* **Song Fade-Out:** One handle at the end of the timeline sets where the fade starts and ends, with a choice of curve shapes. It fades the entire mix, including reverb tails, to complete silence. It is applied after the mastering chain and limiter, and before export dither, so the tone and compression do not change as the song gets quieter. Playback and export both use it, and loudness is measured with the fade included.
* **Clip Gain Is Separate:** Clip Gain (Section 7) changes the level of recorded audio *before* effects, so it also changes how hard a compressor or amp is driven. Volume automation acts *after* effects and changes only loudness.
* **Uncluttered by Default:** Automation stays hidden until wanted. An automated control shows a small marker; expanding it opens one curve lane inline beneath its Band Part, edited with the same smart cursor. There is no automation toolbar or separate automation window.
* **Engine Requirements:** Changes are sample-accurate, compensated for plugin latency, and give the same result at any buffer size. Automating a control must not produce clicks or zipper noise. Curves are prepared off the audio thread and read there without allocation or locks. Hosted plugins receive changes as precisely as their format allows.

## 9. Antigravity Implementation Guardrails & Phased Build Roadmap

To implement this cleanly with **Antigravity (agy / Antigravity IDE)** using /plan and /goal workflows, every milestone must pair feature implementation with automated headless verification so the agent can prove real-time safety and DSP accuracy without manual listening checks on every commit.

### 9.1 Mandatory Agent Rules (.antigravity/rules.md)

1. **Real-Time Sanitizer Gate:** All audio-thread code and unit tests must pass Clang/LLVM Real-Time Sanitizer (RTSan) and non-allocating harness checks; any heap allocation, mutex lock, or syscall inside process_block() fails verification.
2. **Headless Deterministic CLI Renderer:** Maintain a headless daw-cli render binary sharing the exact Rust audio graph so Antigravity can render test projects offline faster than real time and inspect output waveforms programmatically.
3. **Automated DSP Verification Suite:**
    1. Unity pass-through and parallel dry/wet null-cancellation tests (< -130 dBFS residual).
    2. 1-sample Dirac impulse alignment tests verifying exact **Plugin Delay Compensation (PDC)** across asymmetric multi-branch plugin latencies.
    3. Automated frequency-sweep, gain-reduction, true-peak ceiling (<= -1.0 dBTP), and ITU-R BS.1770-4 LUFS meter calibration assertions.
4. **Visual & Interaction Reference Blueprint:** Check the single-file interactive HTML UI prototype (daw_prototype.html) into the repository as the authoritative layout and interaction contract for Antigravity's browser verification agent, enforcing the 4 Lenses, 6 Band Part containers, and Zero-Patchbay UI bans across Phases 2, 4, and 6.

### 9.2 Eight-Phase Implementation Roadmap

1. **Phase 1 — Rust Audio/MIDI Kernel, Safety Latch & Headless Harness:** CoreAudio HAL multi-channel I/O (MOTU UltraLite-mk3), Monitor Feedback Safety Latch + Performer Headphone Cue ("More Me" tilt), CoreMIDI multi-port input, lock-free command queues, 32f/64f audio graph with PDC, multi-core AudioWorkgroup parallel DAG scheduling (no track cap), SSD disk streaming + 24/32f BWF recording, click track, and daw-cli + RTSan test suite.
2. **Phase 2 — Native AppKit/Metal 4-Lens Shell & Solo-Capture UX:** 120 Hz Metal 6-Part timeline (Cmd+1..4 lenses & UI bans), Song Sections, Chord/Lyric teleprompter, 120s Retrospective Capture, Oxygen 25 MIDI Learn + one-button Retake, **Hands-Free Auto-Punch with pre/post-roll**, Swipe-to-Comp loop take lanes, **Bezier tempo ramps / odd pickup bars / headphone section cues**, and journaled .songproj persistence with an automation-ready project format.
3. **Phase 3 — Songbook Sketching, V-Drums Suite & Core Instruments:** Non-linear **Section Jam Variations** & **Chord-Aware Scratch Bandmate** in Cmd+1 Write, Dedicated Drum Grid + Step Sequencer with native Roland TD-27KV CC4/CC16/choke support, Piano Roll with CC64 visual sustain tails, modeled **Tonewheel Organ + Rotary Leslie**, VA/Wavetable synth + Electric Piano, and streaming **SFZ / SF2 / WAV** sampler with starter acoustic drum & piano kits.
4. **Phase 4 — Zero-Patchbay Declarative Graph, Plugin Hosting & Mixing FX:** Compiled Declarative Signal Graph (Studio Room, Band Part submixes, inline Blend %, + Make Room For... dynamic clarity, Cumulative Tone X-Ray), AUv2/AUv3 + CLAP hosting (4a) and VST3 hosting (4b) with crash isolation, Flagship Dynamic FFT EQ + 150–350 Hz warmth collision assistant, Compressor, Saturation, Amp/IR loader, Reverb, Delay, and Tuner. Every effect parameter is automatable by the engine from the start.
5. **Phase 5 — Elastic Timing, Surgical Pitch Repair & Sample Intelligence:** Pre-FX Clip Gain envelopes, **Paste Bounced Audio (Cmd+Shift+V)**, elastic transient warp markers, phase-locked multi-track drum stem quantizing, Master Human Pocket groove tightening, offline graphical note-blob vocal pitch repair, and local audio-embedding **"Find Similar" sample search**.
6. **Phase 6 — 2D Soundstage, Mastering Suite & Export:** 2D Spatial Soundstage canvas, section adjustments, section-assigned Mix Snapshots, Bezier automation, song fade-out, single-song Mastering chain (M/S EQ, Multiband, True-Peak Limiter), ITU-R BS.1770-4 LUFS metering + auto-leveled Reference Track A/B deck, TPDF dithering, and CD/WAV/FLAC/AAC/DAWproject export.
7. **Phase 7 — Advanced Studio Rig, M5 Neural Audio & Stress Polish:** Programmatic CoreAudio Aggregate Device manager (TD-27 28-ch USB + MOTU), Yamaha P-60 External Instrument & **Hardware Re-Amp loop** latency pinger, Free-Time tempo detection + **Live Drum Tempo Following**, **Audio-to-Chords / Hum-to-MIDI**, **On-Device M5 Neural-Engine Stem Separation**, and the **128-stream / 64-sample M5 (24 GB RAM) stress benchmark suite**.
8. **Phase 8 — v2 Album & Pro-Interop Horizon: Multi-Song EP / Album Mastering Sequence Workspace** (cross-song LUFS cohesion, gap/crossfade sequencing, album metadata/batch bounce) and **ARA2 plugin extension** hosting.
