---
name: Engineering Task
about: Scoped Tonewood milestone task with mandatory Antigravity verification gates
title: "[PX.Y] "
labels: []
assignees: ""
---

## Summary & Specification Reference
- **Phase Milestone:** Phase X — ...
- **Spec Section:** Section ... of `docs/SPECIFICATION.md`
- **Dependencies:** #...

## Deliverables
- [ ] ...

## Mandatory Antigravity Verification Gates (`.antigravity/rules.md`)
- [ ] **RTSan / Zero-Alloc:** Zero heap allocations, locks, syscalls, or Swift/Obj-C calls inside `process_block()` / CoreAudio callback
- [ ] **Headless `daw-cli`:** Offline deterministic render test covers the new DSP/routing/export path
- [ ] **DSP Accuracy:** Unity/dry-wet null `< -130 dBFS`, Dirac impulse PDC `0-sample` drift, `<= -1.0 dBTP`, or ITU-R BS.1770-4 LUFS assertion (if applicable)
- [ ] **UI Blueprint & Bans (`daw_prototype.html`):** Verified against 4-Lens layout, 6 Band Parts, docked Tone Strip (no floating windows/3D knobs), single smart cursor + `Cmd+K`, and zero Bus/Aux patchbay widgets (if applicable)
