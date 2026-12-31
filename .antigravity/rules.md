# Tonewood — Mandatory Antigravity Engineering & UI Guardrails

Every feature milestone in **Tonewood** pairs implementation with automated headless and browser verification so Antigravity (`/plan`, `/goal`, and `/teamwork` workflows) proves real-time audio safety, DSP accuracy, and zero-clutter UX compliance on every pull request.

---

## 1. Real-Time Sanitizer (RTSan) & Audio-Thread Invariants Gate

All real-time audio/MIDI callback code (`process_block()`, CoreAudio HAL render callbacks, and graph node processors) must obey strict real-time invariants:

- **Zero heap allocations or deallocations:** No `malloc`, `free`, `Box::new`, `Vec::push`, `String`, `Arc::new`, or dynamic resizing on the audio thread.
- **Zero blocking primitives:** No `Mutex`, `RwLock`, `Condvar`, semaphore waits, or thread sleeps.
- **Zero syscalls or I/O:** No file reads/writes, network calls, logging syscalls, or Mach traps on the render thread.
- **Zero managed runtime calls:** No Swift ARC retain/release or Objective-C message dispatch inside the CoreAudio render callback.
- **Cross-thread communication:** All UI-to-engine commands and metering/spectrum readbacks must use pre-allocated lock-free SPSC/MPSC ring buffers, RCU pointer-swapped immutable graph snapshots, and smoothed atomics.
- **CI / Test Gate:** All audio-thread unit and integration tests must pass Clang/LLVM **Real-Time Sanitizer (RTSan)** and non-allocating allocator harness assertions. Any violation fails verification.

---

## 2. Headless Deterministic CLI Renderer (`daw-cli`)

- Maintain the `daw-cli` binary sharing the **exact Rust audio/MIDI DAG** used by the macOS application.
- Every DSP node, automation curve, tempo map, declarative routing rule (`Studio Room`, `Band Part` submixes, `Blend %`, `+ Make Room For...`), and export format must be exercisable deterministically offline faster than real time via `daw-cli render`.
- Pull requests touching the audio graph or DSP must include automated `daw-cli` offline render tests inspecting output waveforms, RMS/peak envelopes, or FFT spectra programmatically.

---

## 3. Automated DSP Verification Suite

All DSP processors and graph routing compilers must pass automated numerical verification:

1. **Unity & Dry/Wet Null Cancellation:** Unity pass-through and phase-aligned parallel `Blend %` dry/wet null-cancellation tests must leave **`< -130 dBFS`** residual error.
2. **Sample-Accurate Plugin Delay Compensation (PDC):** 1-sample Dirac impulse alignment tests across asymmetric multi-branch serial inserts, parallel splits, `+ Make Room For...` dynamic EQ edges, and Band Part submixes must align to **0 samples** of relative phase drift.
3. **Metering, Dynamics & Mastering Calibration:**
   - Sine frequency-sweep and gain-reduction transfer-curve assertions for EQ and dynamics modules.
   - True-Peak Brickwall Limiter inter-sample peak ceiling verified at **`<= -1.0 dBTP`** (or configured dBTP ceiling).
   - **ITU-R BS.1770-4** Integrated, Short-Term, and Momentary LUFS meter calibration verified against EBU Tech 3341 / BS.1770 reference test signals.

---

## 4. Visual & Interaction Reference Blueprint (`daw_prototype.html`) & Hard UI Bans

[`daw_prototype.html`](../daw_prototype.html) checked into the repository root is the authoritative layout and interaction contract across Phases 2, 4, and 6.

### Required Structural Architecture
- **6–8 Musical Band Part Containers** (`Vocals`, `Acoustic Guitars`, `Electric Guitars`, `Keys / Organ`, `Bass`, `Drums`) instead of a 36-row track spreadsheet, keeping sub-lanes (`Lead`, `Double`, `Harmonies`, multi-mic `Neck <-> Body`, `DI <-> Amp`, 28-ch TD-27 stems) encapsulated until expanded inline.
- **Four Single-Keystroke Lenses (`Cmd+1` to `Cmd+4`):**
  1. `Cmd+1` **Write** (Songbook View — Sections, Chord/Lyric sheet, Capo helper, Scratchpad, Section Jam Variations, Chord-Aware Scratch Bandmate)
  2. `Cmd+2` **Track** (8-Foot Performer View — High-contrast Teleprompter, input level bars that turn amber with "Too loud", Bar/Take counter, zero small mixer widgets)
  3. `Cmd+3` **Sculpt** (Context-Morphing Split View — Compact 6-Part timeline above, scrolling in its own area, with the Tone Strip pinned below and the window never scrolling; lower editor morphs to Vocal Pitch Blobs/Comping, Named V-Drums Grid + CC4/CC16, CC64 Sustain-Tail Piano Roll + B3 Drawbars, or Transient Warp & Master Human Pocket)
  4. `Cmd+4` **Stage & Master** (2D Spatial Soundstage Canvas + Band Part faders + ITU-R BS.1770-4 LUFS/True-Peak + Auto-LUFS Reference A/B Deck)

### Tooltips
Every control in the app must have an informative tooltip. A control is anything on screen that a person can click, drag, type in or choose from: buttons, sliders, pickers, toggles, steppers, text fields, and custom targets such as timeline blocks and the parts on the stage.

- **Say what it does, in a musician's words.** Tell the reader something that the label does not. `Silence Bass` is informative on a `Mute` button, and `Mute` is not.
- **Follow the control's state.** Name the part, take or section it acts on, and say what a click will do now: `Hear Bass again` once the part is muted.
- **Give the keyboard shortcut** if there is one: `Play or stop (Space)`.
- **Say why a control is disabled** and, if it helps, what would enable it: `Nothing to undo`.
- **Use `.help(...)` in SwiftUI and `toolTip` in AppKit.** Keep the accessibility label as well, because a tooltip does not replace it.
- **Never hide something essential in a tooltip.** Warnings and errors stay visible on screen in words.

Menu items and the buttons in system alerts are exempt, so their titles must say in full what they do.

A pull request that adds or changes a control must add or update its tooltip. A control without one fails `gate:ui-blueprint`.

### Permanent Anti-Clutter UI & Scope Bans
- **Red means recording and nothing else.** Warnings are amber with words.
- **Mute, solo and level live in each Band Part header** (hover, focus or selection; visible while muted or soloed).
1. **Ban Floating Plugin Windows:** Built-in tone/FX processors must render inline inside the docked bottom **Tone Strip** with clean vector controls (**zero skeuomorphic 3D rotary knobs**). Third-party AUv2/AUv3/CLAP/VST3 plugin GUIs open inside a **single anchored popover frame** that auto-dismisses on click-away.
2. **Ban Multi-Tool Cursor Palettes:** Zero pointer/scissors/fade/mute toolbars. Use **one smart context-aware cursor** (corners to fade, center line for pre-FX clip gain, edges to trim/split) paired with the **`Cmd+K` Musical Command Palette**.
3. **Ban User-Visible Patchbays, Numbered Buses & Aux Sends:** Never expose `Bus 1–32`, `Aux Return` tracks, pre/post-fader send slots, or sidechain key-bus dropdowns anywhere in the UI.
4. **Ban Live Real-Time Auto-Tune:** Pitch correction is strictly offline, surgical post-take graphical note-blob repair preserving natural monitoring and zero latency.
5. **Explicit Anti-Bloat Exclusions:** Permanently exclude Dolby Atmos / surround panning, engraved orchestral score notation, Max-for-Live visual DSP patching, SMPTE film/video post-production scoring, and multi-laptop LAN jam streaming (Link Audio).

---

## 5. GitHub Issue & Milestone Coordination Protocol

Antigravity sessions coordinate development through GitHub Milestones (`First real take`, then `Phase 1` .. `Phase 8`), Issues, and the Project roadmap on `houlette/tonewood`:

1. **Discover Work:** Take issues from the `First real take` milestone before those of a Phase (see [`AGENTS.md`](../AGENTS.md)). Query them via `gh issue list -R houlette/tonewood --milestone "<Milestone Title>" --state open`.
2. **Respect Dependencies:** Implement issues in dependency order within each Phase (`[P1.1]` -> `[P1.2]` -> ...).
3. **Branching & PRs:** Work on descriptive feature branches (`feat/issue-<N>-<short-slug>`). Never push unverified audio-thread or UI code directly to `main`.
4. **Verification Evidence:** Every PR body must cite `Part of #<N>`, or `Closes #<N>` if it finishes the last of the issue, and paste the passing test/verification commands (`RTSan`, `daw-cli`, DSP verification assertions, or `daw_prototype.html` UI contract checks).
