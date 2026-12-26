# Tonewood

**A musician-first native macOS Digital Audio Workstation (DAW)** for solo folk-rock and Americana production—built to capture multi-part vocal harmonies, layered acoustic and electric guitars, live V-Drums, piano, Wurlitzer, and Hammond B3 organ without spreadsheet track sprawl or 1970s patchbay routing.

> **Status:** Specification, Antigravity guardrails, 8-phase roadmap, and interactive UI reference blueprint (`daw_prototype.html`) ready for Phase 1 implementation.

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
1. **`Cmd+1` Write (Songbook View):** Song sections, bar-locked Chord & Lyric sheet, Capo transposition helper, Ideas Scratchpad, non-linear Section Jam Variations, and Chord-Aware Scratch Bandmate.
2. **`Cmd+2` Track (8-Foot Performer View):** Across-the-room high-contrast Lyric & Chord Teleprompter, peripheral-vision input headroom halo, take/auto-punch counter, and zero small mixer widgets.
3. **`Cmd+3` Sculpt (Context-Morphing Split View):** Compact 6-Part timeline above; lower precision editor automatically morphs for Vocals (Swipe-to-Comp + offline surgical note-blob pitch repair), Drums (TD-27 kit grid + CC4/CC16), Keys (CC64 piano roll + B3 drawbars), or Guitars/Bass (transient warp + Master Human Pocket).
4. **`Cmd+4` Stage & Master:** Interactive 2D Spatial Soundstage Canvas (L/R pan + Studio Room depth), Band Part faders, Mix Snapshots, ITU-R BS.1770-4 LUFS/True-Peak metering, and Auto-LUFS-matched Reference A/B Deck.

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
- **Native UI & Graphics:** **SwiftUI** + **AppKit & Metal (`CAMetalLayer`)** at 120 Hz ProMotion, XPC out-of-process AUv2/AUv3/CLAP/VST3 hosting, bridged to Rust via lock-free C ABI
- **Budgets:** `<= 5.0 ms` round-trip at `48 kHz / 64 samples`, `128+` simultaneous `32f` streams (`64f` summing) under `< 40%` M5 CPU and `< 1.5 GB` resident RAM

### Reference Hardware Peripherals
- **MOTU UltraLite-mk3 Hybrid** (10-in/14-out CoreAudio + 5-pin DIN MIDI + Monitor Feedback Safety Latch + `"More Me"` cue tilt)
- **Roland TD-27KV V-Drums** (USB MIDI CC4/CC16/choke + 28-channel USB Audio aggregate mode + Master Human Pocket)
- **Yamaha P-60 Keyboard** (External Instrument MIDI+TRS return with latency offset & CC64 sustain tails)
- **M-Audio Oxygen 25** (Plug-and-play transport + one-click MIDI Learn on 8 knobs)

---

## Repository Guide

| File | Purpose |
| --- | --- |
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
