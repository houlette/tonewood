# Tonewood — Engineering Roadmap & Verification Matrix

This document summarizes Tonewood's **8-phase build plan**, Apple Silicon performance targets, reference studio hardware rig, and mandatory verification gates tracked across GitHub Milestones and Issues on [`houlette/tonewood`](https://github.com/houlette/tonewood/milestones).

For complete requirements, see [`SPECIFICATION.md`](SPECIFICATION.md). For enforced agent rules, see [`.antigravity/rules.md`](../.antigravity/rules.md).

---

## Performance & Memory Budgets (Apple Silicon M5 / 24 GB Unified Memory)

| Metric | Target Budget | Verification Method |
| --- | --- | --- |
| Round-trip monitoring latency (`48 kHz / 64 samples`) | `<= 5.0 ms` | CoreAudio HAL loopback ping (`[P1.4]`, `[P7.2]`) |
| Virtual instrument playability | Stable `32-sample` buffer | Real-time stress suite (`[P7.2]`) |
| Simultaneous active streams (channel EQ + dynamics, `64f` summing) | `128+` streams, `< 40%` M5 CPU | AudioWorkgroup DAG stress benchmark (`[P7.2]`) |
| Core DAW resident memory (`128-stream` project, excl. 3rd-party plugins) | `< 1.5 GB` unified RAM | SSD streaming (`64–128 KB` header pre-cache) (`[P1.3]`, `[P7.2]`) |
| Unity & dry/wet parallel null cancellation | `< -130 dBFS` residual | Automated DSP suite via `daw-cli` (`[P1.1]`, `[P4.1]`) |
| Plugin Delay Compensation (PDC) alignment | `0 samples` drift | 1-sample Dirac impulse across asymmetric DAG (`[P1.2]`) |
| True-Peak Brickwall Limiter ceiling | `<= -1.0 dBTP` | ITU-R BS.1770-4 inter-sample peak assertion (`[P6.2]`) |

---

## Reference Studio Rig (First-Class Validation Targets)

| Peripheral | Connection | Primary Integration Milestones |
| --- | --- | --- |
| **MOTU UltraLite-mk3 Hybrid** | USB 2.0 CoreAudio (`10-in / 14-out`) + 5-pin DIN MIDI | Phase 1 (`[P1.4]`), Phase 7 (`[P7.1]`) |
| **Roland TD-27KV V-Drums** | USB MIDI or 28-ch USB Audio + MIDI | Phase 3 (`[P3.2]`), Phase 7 (`[P7.1]`, `[P7.2]`) |
| **Yamaha P-60 Keyboard** | 5-pin DIN MIDI Out (MOTU) + Stereo TRS Line Audio | Phase 3 (`[P3.3]`), Phase 7 (`[P7.1]`) |
| **M-Audio Oxygen 25** | Class-Compliant USB MIDI (25 keys, 8 knobs, transport) | Phase 2 (`[P2.4]`) |

---

## Eight-Phase Milestone Overview

| Phase | Milestone Focus | Key Issues | Mandatory Gates |
| --- | --- | --- | --- |
| **Phase 1** | Rust Audio/MIDI Kernel, Safety Latch & Headless Harness | `[P1.1]`–`[P1.4]` | `gate:rtsan`, `gate:daw-cli`, DSP PDC & Null |
| **Phase 2** | Native AppKit/Metal 4-Lens Shell & Solo-Capture UX | `[P2.1]`–`[P2.5]` | `gate:ui-blueprint`, `gate:rtsan`, `gate:daw-cli` |
| **Phase 3** | Songbook Sketching, V-Drums Suite & Core Instruments | `[P3.1]`–`[P3.5]` | `gate:rtsan`, `gate:daw-cli`, `gate:ui-blueprint` |
| **Phase 4** | Zero-Patchbay Declarative Graph, Plugin Hosting & Mixing FX | `[P4.1]`–`[P4.4]` | `gate:rtsan`, `gate:daw-cli`, `gate:ui-blueprint`, Null & PDC |
| **Phase 5** | Elastic Timing, Surgical Pitch Repair & Sample Intelligence | `[P5.1]`–`[P5.3]` | `gate:rtsan`, `gate:daw-cli`, `gate:ui-blueprint` |
| **Phase 6** | 2D Soundstage, Mastering Suite & Export | `[P6.1]`–`[P6.2]` | `gate:daw-cli`, `gate:ui-blueprint`, LUFS & `-1.0 dBTP` |
| **Phase 7** | Advanced Studio Rig, M5 Neural Audio & Stress Polish | `[P7.1]`–`[P7.2]` | `gate:rtsan`, `gate:daw-cli`, `128-stream / 64-spl` stress |
| **Phase 8** | v2 Album Sequence Workspace & ARA2 Interop | `[P8.1]` | `gate:daw-cli`, `gate:ui-blueprint`, cross-song LUFS |

> Note on Phase 4 plugin hosting order: **AUv2/AUv3 + CLAP (4a)** precede **VST3 (4b)** inside `[P4.4]` with XPC crash isolation and single anchored popovers.
