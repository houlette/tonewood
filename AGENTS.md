# AGENTS.md — Tonewood Workspace Rules for Antigravity

Welcome to **Tonewood** (`houlette/tonewood`), a musician-first native macOS Digital Audio Workstation built for solo folk-rock and Americana production on Apple Silicon (M5 / 24 GB unified memory).

Before planning or writing code in this repository, read:
- **Full Product & Engineering Specification:** [`docs/SPECIFICATION.md`](docs/SPECIFICATION.md)
- **Mandatory Engineering & UI Guardrails:** [`.antigravity/rules.md`](.antigravity/rules.md)
- **8-Phase Build Roadmap & Issue Matrix:** [`docs/ROADMAP.md`](docs/ROADMAP.md)
- **Visual & Interaction Reference Blueprint:** [`daw_prototype.html`](daw_prototype.html)
- **UX Style Guide, before changing anything on screen:** [`STYLE_GUIDE.md`](STYLE_GUIDE.md). Check the change against its section 12, and delete a known gap from its list when you fix it.

---

## Non-Negotiable Architecture & Guardrails

1. **Locked Apple Silicon Stack:**
   - **Real-Time Audio/MIDI & DSP Kernel:** Rust (`arm64` native, NEON SIMD + Apple Accelerate `vDSP` FFI, `AudioWorkgroup` parallel P-core scheduling), bridged via lock-free C ABI.
   - **Native macOS Shell & 120 Hz Canvas:** SwiftUI (chrome, browsers, inspectors) + AppKit & Metal (`CAMetalLayer` 120 Hz timeline, zero-copy unified-memory waveforms, FFT spectrum overlays, XPC out-of-process AU/CLAP/VST3 hosting).
2. **Performance & Memory Budgets:**
   - `<= 5.0 ms` round-trip monitoring latency at `48 kHz / 64-sample` buffer (stable `32-sample` virtual instrument playability).
   - Sustain `128+` simultaneous `48 kHz / 32f` streams (with channel EQ & dynamics, `64f` bus summing) under `< 40%` M5 CPU and `< 1.5 GB` resident RAM via direct-from-disk SSD header pre-caching (64–128 KB).
   - **Monitor Feedback Safety Latch:** Automatically mute MOTU UltraLite-mk3 main speaker outputs whenever a live microphone input is record-armed, routing playback strictly to headphones with `"More Me <-> More Band"` tilt and unprinted headphone `Comfort Reverb`.
3. **Mandatory Verification Gates (see [`.antigravity/rules.md`](.antigravity/rules.md)):**
   - **RTSan / Zero-Alloc Gate:** Zero heap allocations, zero locks, zero syscalls, and zero Swift/Obj-C runtime calls inside `process_block()`.
   - **Headless `daw-cli` Gate:** Every engine/DSP feature must be testable offline via `daw-cli`.
   - **DSP Numerical Gate:** `< -130 dBFS` unity & parallel dry/wet null cancellation; `0-sample` Dirac impulse PDC alignment across asymmetric branches; `<= -1.0 dBTP` true-peak limiter ceiling; calibrated ITU-R BS.1770-4 LUFS metering.
   - **UI Blueprint & Anti-Clutter Bans (`daw_prototype.html`):** Strictly enforce the 4 Lenses (`Cmd+1..4`), 6–8 Band Part containers, docked Tone Strip (zero floating windows, zero skeuomorphic 3D knobs, single anchored 3rd-party popover), single smart cursor + `Cmd+K` palette (zero toolbars), and zero user-visible patchbays / numbered `Bus 1–32` / `Aux Sends`.
   - **Tooltips:** Every control in the app must have an informative tooltip that says what it does, and why if it is disabled (see section 4 of [`.antigravity/rules.md`](.antigravity/rules.md)).

---

## Coordinating Work via GitHub Issues & Milestones

All engineering work is tracked in GitHub Milestones and Issues on `houlette/tonewood`. **`First real take` comes first:** record a take in the app, see it, balance it and hear it back. `Phase 1` through `Phase 8` hold everything else.

```bash
# What comes first
gh issue list -R houlette/tonewood --state open --milestone "First real take"

# All open issues
gh issue list -R houlette/tonewood --state open --limit 30 --json number,title,milestone,labels

# View full acceptance criteria & verification gates for a specific issue
gh issue view <NUMBER> -R houlette/tonewood
```

- Pick the next unblocked issue in `First real take`. Start on a Phase Milestone only when nothing there is left that an agent can do, or when asked to.
- Prefer finishing something in the app (`needs:app`) to starting a new engine feature.
- `needs:ears-or-hardware` marks work that includes a person listening, or testing on real audio hardware. Never tick those boxes from automated tests.
- [`docs/HUMAN_TESTS.md`](docs/HUMAN_TESTS.md) holds the steps and expected result for everything a person has to check, numbered by issue (`81-2`). A PR that adds or changes something a person should try adds or updates its tests there, in words that match the screen. Never change a Result line unless the user reports that result. When asked to sync, tick the boxes named under "Ticks" for tests that passed, report failures in the issue, remove sections of closed issues, and run `./scripts/check-human-tests.sh`.
- Create a dedicated branch `feat/issue-<NUMBER>-<slug>`, implement with tests passing every applicable gate (`gate:rtsan`, `gate:daw-cli`, `gate:ui-blueprint`), and open a PR.
- Write `Part of #<NUMBER>` in the PR while anything in the issue is open, its app side and its checks by ear or on hardware included. Write `Closes #<NUMBER>` only when the PR finishes the last of it.
- CI checks pull requests on Linux only. Before a merge, `./scripts/check-mac.sh --report` has to pass on a Mac with Xcode. If you are not on one, say in the PR that it has not run. Never run it on code from outside the project.
- When the PR is merged, tick what it finished in the issue, and update the issue's status.

---

## Model Selection for Claude Agents

- **Opus:** planning, design decisions and reviewing difficult changes.
- **Sonnet:** routine coding and execution tasks.
- **Haiku:** basic administrative work.
