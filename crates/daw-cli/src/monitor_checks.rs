//! P1.4 headless coverage (hardware independent): the Monitor Feedback Safety
//! Latch, the headphone cue, unprinted Comfort Reverb and MIDI timing, run
//! through the exact kernel code paths, plus the `daw-cli monitor` renderer.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tonewood_dsp::{
    read_bwf_wav, ClickConfig, ClickGenerator, FolkChordSynthesizer, SampleRate, SineGenerator,
    WavBitDepth, WavSpec,
};
use tonewood_kernel::{
    build_monitor, capture_channel, midi_input, CaptureConfig, CaptureStatus, ClockAnchor,
    InputKind, LatchReason, MidiMessage, MonitorBlock, MonitorConfig, MonitorController,
    MonitorEngine, MonitorSettings, MonitoringMode, OutputRole, PortId, HEADPHONE_CEILING,
};

use crate::graph_checks::GraphCheck;

const BLOCK: usize = 64;
const MIC: usize = 0;
/// Outputs: mains L/R, then headphones L/R.
const OUTPUTS: usize = 4;

/// One mic input, mains and headphone pairs.
fn settings(monitored: bool) -> MonitorSettings {
    let mut s = MonitorSettings::new(1, OUTPUTS);
    s.inputs[MIC].kind = InputKind::Mic;
    s.inputs[MIC].monitored = monitored;
    s.outputs = vec![
        OutputRole::Mains,
        OutputRole::Mains,
        OutputRole::Headphones,
        OutputRole::Headphones,
    ];
    s
}

fn monitor(rate: SampleRate) -> (MonitorEngine, MonitorController) {
    build_monitor(MonitorConfig {
        sample_rate: rate,
        num_inputs: 1,
        num_outputs: OUTPUTS,
        max_frames: 512,
    })
}

/// Runs `mic` and `playback` (on both sides) through `engine` in blocks,
/// calling `before` ahead of each one with its start frame.
fn run(
    engine: &mut MonitorEngine,
    mic: &[f32],
    playback: &[f32],
    click: &[f32],
    block: usize,
    mut before: impl FnMut(usize, &[f32]) -> Result<(), String>,
) -> Result<Vec<Vec<f32>>, String> {
    let total = mic.len();
    let mut out = vec![vec![0.0_f32; total]; OUTPUTS];
    let mut pos = 0;
    while pos < total {
        let n = block.min(total - pos);
        let raw = &mic[pos..pos + n];
        before(pos, raw)?;
        let inputs: [&[f32]; 1] = [raw];
        let pb: [&[f32]; 1] = [&playback[pos..pos + n]];
        let mut outs: Vec<&mut [f32]> = out.iter_mut().map(|c| &mut c[pos..pos + n]).collect();
        engine.process_block(
            MonitorBlock {
                inputs: &inputs,
                playback: &pb,
                click: click.get(pos..pos + n).unwrap_or(&[]),
                cues: &[],
            },
            &mut outs,
            n,
        );
        pos += n;
    }
    Ok(out)
}

fn sine(rate: SampleRate, hz: f64, level: f64, frames: usize) -> Vec<f32> {
    let mut osc = SineGenerator::new(hz, level, rate);
    let mut v = vec![0.0; frames];
    osc.fill_slice(&mut v);
    v
}

fn check(name: &'static str, result: Result<String, String>) -> GraphCheck {
    let (passed, detail) = match result {
        Ok(detail) => (true, detail),
        Err(detail) => (false, detail),
    };
    GraphCheck {
        name,
        passed,
        detail,
        residual_dbfs: None,
    }
}

fn ensure(ok: bool, what: impl Into<String>) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(what.into())
    }
}

fn latch_at(rate: SampleRate) -> Result<usize, String> {
    let hz = rate.as_hz() as usize;
    let (arm, disarm) = (hz / 2, hz);
    let total = hz * 2;
    let playback = vec![0.5_f32; total];
    let mic = sine(rate, 997.0, 0.9, total);
    let silent_mic = vec![0.0_f32; total];
    let render = |source: &[f32]| -> Result<Vec<Vec<f32>>, String> {
        let (mut engine, mut ctl) = monitor(rate);
        ctl.configure(settings(true)).map_err(|e| e.to_string())?;
        // Split blocks so that arm and disarm fall on block starts.
        let mut out = vec![Vec::new(); OUTPUTS];
        for (from, to, armed) in [(0, arm, false), (arm, disarm, true), (disarm, total, false)] {
            ctl.set_armed(MIC, armed).map_err(|e| e.to_string())?;
            let part = run(
                &mut engine,
                &source[from..to],
                &playback[from..to],
                &[],
                BLOCK,
                |_, _| Ok(()),
            )?;
            for (all, part) in out.iter_mut().zip(part) {
                all.extend(part);
            }
        }
        Ok(out)
    };
    let out = render(&mic)?;
    let without_mic = render(&silent_mic)?;
    ensure(
        out[0] == without_mic[0] && out[1] == without_mic[1],
        "mic signal in the mains",
    )?;
    ensure(out[2] != without_mic[2], "mic missing from headphones")?;
    ensure(out[0][arm - 1] == 0.5, "mains not open before arming")?;
    let closed = (arm..total)
        .find(|&i| out[0][i] == 0.0)
        .ok_or("mains never muted")?;
    let engage = closed - arm + 1;
    ensure(engage as f64 <= 0.005 * hz as f64, "engage over 5 ms")?;
    let reopen = disarm + hz / 4;
    ensure(
        out[0][closed..reopen].iter().all(|&s| s == 0.0),
        "not exactly zero while engaged and held",
    )?;
    ensure(out[0][reopen] > 0.0, "no release after the hold")?;
    ensure(out[0][reopen + hz / 50 + 1] == 0.5, "fade-in over 20 ms")?;
    Ok(engage)
}

fn check_latch() -> GraphCheck {
    let result = SampleRate::ALL
        .into_iter()
        .map(|rate| {
            latch_at(rate)
                .map(|n| format!("{}: {n} spl", rate.as_hz()))
                .map_err(|e| format!("{} Hz: {e}", rate.as_hz()))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|v| {
            format!(
                "engage [{}], 250 ms hold, 20 ms fade-in, mic never in mains",
                v.join(", ")
            )
        });
    check("monitor_safety_latch", result)
}

fn cue_tilt() -> Result<String, String> {
    let rate = SampleRate::Hz48000;
    let total = 24_000;
    let mic = vec![0.25_f32; total];
    let playback = vec![0.5_f32; total];
    for (tilt, expected) in [
        (-1.0, 0.25),
        (-0.5, 0.5),
        (0.0, 0.75),
        (0.5, 0.625),
        (1.0, 0.5),
    ] {
        let (mut engine, mut ctl) = monitor(rate);
        ctl.configure(settings(true)).map_err(|e| e.to_string())?;
        ctl.set_tilt(tilt);
        let out = run(&mut engine, &mic, &playback, &[], BLOCK, |_, _| Ok(()))?;
        let got = out[2][total - 1];
        ensure(got == expected, format!("tilt {tilt}: {got} != {expected}"))?;
    }
    Ok("-1 / -0.5 / 0 / 0.5 / 1: unity at centre, one side attenuated, full tilt mutes".into())
}

fn temp_path(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "tonewood_cli_{tag}_{}_{nanos}.wav",
        std::process::id()
    ))
}

/// Records the mic through [`tonewood_kernel::CaptureTap`] while the cue has
/// Comfort Reverb on.
fn reverb_not_printed() -> Result<String, String> {
    let rate = SampleRate::Hz48000;
    let total = 48_000;
    let mic = sine(rate, 440.0, 0.4, total);
    let silence = vec![0.0_f32; total];
    let (mut engine, mut ctl) = monitor(rate);
    ctl.configure(settings(true)).map_err(|e| e.to_string())?;
    ctl.set_armed(MIC, true).map_err(|e| e.to_string())?;
    ctl.set_reverb_level(1.0);
    let (mut tap, mut writer) = capture_channel(CaptureConfig {
        channels: 1,
        ..CaptureConfig::default()
    });
    let path = temp_path("unprinted");
    writer
        .arm(&path, &WavSpec::new(rate, 1, WavBitDepth::Float32))
        .map_err(|e| e.to_string())?;
    ensure(tap.punch_in(0), "punch-in refused")?;
    let out = run(&mut engine, &mic, &silence, &[], BLOCK, |_, raw| {
        tap.push(&[raw], raw.len());
        Ok(())
    })?;
    tap.punch_out();
    let status = writer.service().map_err(|e| e.to_string());
    let decoded = read_bwf_wav(&path).map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&path);
    ensure(
        matches!(status?, CaptureStatus::Finished(_)),
        "capture not finalized",
    )?;
    let recorded = decoded?.channels.swap_remove(0);
    let bits = |v: &[f32]| v.iter().map(|s| s.to_bits()).collect::<Vec<_>>();
    ensure(
        bits(&recorded) == bits(&mic),
        "take differs from the raw input",
    )?;
    let wet = out[2]
        .iter()
        .zip(&mic)
        .skip(total / 2)
        .fold(0.0_f32, |m, (o, i)| m.max((o - i).abs()));
    ensure(wet > 0.01, "reverb not audible in the cue")?;
    ensure(
        out[0].iter().chain(&out[1]).all(|&s| s == 0.0),
        "reverb or mic in the mains",
    )?;
    Ok(format!(
        "{total} frames captured bit-exact while cue reverb peaked at {wet:.3}"
    ))
}

fn hardware_direct() -> Result<String, String> {
    let rate = SampleRate::Hz48000;
    let total = 24_000;
    let mic = sine(rate, 330.0, 0.5, total);
    let silence = vec![0.0_f32; total];
    let render = |level: f32| -> Result<(Vec<Vec<f32>>, bool, LatchReason), String> {
        let (mut engine, mut ctl) = monitor(rate);
        let mut s = settings(true);
        s.mode = MonitoringMode::HardwareDirect;
        s.inputs[MIC].armed = true;
        ctl.configure(s).map_err(|e| e.to_string())?;
        ctl.set_reverb_level(level);
        let out = run(&mut engine, &mic, &silence, &[], BLOCK, |_, _| Ok(()))?;
        let status = ctl.status();
        Ok((out, status.hardware_direct_mic_risk, status.reason))
    };
    let (dry, risk, reason) = render(0.0)?;
    ensure(
        dry.iter().all(|c| c.iter().all(|&s| s == 0.0)),
        "dry Me in the software cue",
    )?;
    ensure(
        risk && reason == LatchReason::MicArmed,
        "status does not flag CueMix risk",
    )?;
    let (wet, ..) = render(0.8)?;
    ensure(wet[2].iter().any(|s| s.abs() > 0.01), "no wet reverb")?;
    Ok("dry Me omitted, wet reverb present, CueMix mic risk flagged".into())
}

fn midi_timing() -> Result<String, String> {
    let rate = 48_000_u32;
    let (mut inputs, mut merger) = midi_input(2, 64, 256, rate);
    let anchor = ClockAnchor {
        host_ns: 5_000_000_000,
        sample_time: 96_000,
    };
    let at = |frame: u64| anchor.host_ns + (frame * 1_000_000_000 + u64::from(rate) / 2) / 48_000;
    // Frames relative to the anchor, alternating between a byte-stream port
    // and a UMP port, out of order across ports and spanning two blocks.
    let port0 = [3_u64, 17, 63, 90];
    let port1 = [0_u64, 17, 40, 127];
    for (i, &f) in port0.iter().enumerate() {
        inputs[0].push_bytes(at(f), &[0x90, 60 + i as u8, 100]);
    }
    for (i, &f) in port1.iter().enumerate() {
        inputs[1].push_ump(at(f), &[0x2090_0064 | ((70 + i as u32) << 8)]);
    }
    let mut got = Vec::new();
    for block in 0..2_u64 {
        for e in merger.collect(anchor, anchor.sample_time + block * 64, 64) {
            let MidiMessage::NoteOn { key, .. } = e.message else {
                return Err(format!("unexpected {:?}", e.message));
            };
            got.push((block * 64 + u64::from(e.offset), e.port, key));
        }
    }
    let (a, b) = (PortId(0), PortId(1));
    let expected = [
        (0, b, 70),
        (3, a, 60),
        (17, a, 61),
        (17, b, 71),
        (40, b, 72),
        (63, a, 62),
        (90, a, 63),
        (127, b, 73),
    ];
    ensure(got == expected, format!("merged {got:?}"))?;
    Ok("2 ports (bytes + UMP), 8 events, sample-exact offsets in time order".into())
}

/// The cue mix is bit-identical below the headphone ceiling and held at it
/// above, on both sides alike.
fn headphone_limiter() -> Result<String, String> {
    let rate = SampleRate::Hz48000;
    let total = 48_000;
    let silent_mic = vec![0.0_f32; total];
    let render = |level: f64| -> Result<(Vec<f32>, Vec<Vec<f32>>), String> {
        let playback = sine(rate, 997.0, level, total);
        let (mut engine, mut ctl) = monitor(rate);
        ctl.configure(settings(true)).map_err(|e| e.to_string())?;
        let out = run(&mut engine, &silent_mic, &playback, &[], BLOCK, |_, _| {
            Ok(())
        })?;
        Ok((playback, out))
    };
    let (quiet, out) = render(0.8)?;
    ensure(
        out[2] == quiet && out[3] == quiet,
        "cue changed below the ceiling",
    )?;
    let (loud, out) = render(4.0)?;
    let peak = out[2]
        .iter()
        .chain(&out[3])
        .fold(0.0_f32, |m, s| m.max(s.abs()));
    ensure(
        peak <= HEADPHONE_CEILING && peak > HEADPHONE_CEILING * 0.999,
        format!("cue peak {peak} with a +12 dB input"),
    )?;
    ensure(out[2] == out[3], "sides limited differently")?;
    // Zero latency: the loud render's first sample is already limited in place.
    ensure(
        out[2][0] == loud[0].clamp(-HEADPHONE_CEILING, HEADPHONE_CEILING),
        "limiter delays the signal",
    )?;
    Ok("bit-identical at -1.9 dBFS; +12 dBFS held at -1 dBFS, no latency, linked".into())
}

pub fn run_monitor_checks() -> Vec<GraphCheck> {
    vec![
        check_latch(),
        check("headphone_cue_tilt", cue_tilt()),
        check("headphone_limiter", headphone_limiter()),
        check("comfort_reverb_not_printed", reverb_not_printed()),
        check("hardware_direct_monitoring", hardware_direct()),
        check("midi_timing_merge", midi_timing()),
    ]
}

/// Settings of one `daw-cli monitor` render.
pub struct MonitorRender {
    pub rate: SampleRate,
    pub block: usize,
    pub frames: usize,
    pub tilt: f32,
    pub reverb: f32,
    pub mode: MonitoringMode,
    /// Frames at which the mic is record-armed and disarmed.
    pub arm_at: usize,
    pub disarm_at: usize,
}

/// A rendered stereo pair of each destination.
pub struct MonitorAudio {
    pub mains: Vec<Vec<f32>>,
    pub cue: Vec<Vec<f32>>,
}

/// Renders a demo scene: chord playback, a sine "mic" and the click in the cue.
pub fn render_monitor(r: &MonitorRender) -> Result<MonitorAudio, String> {
    let mic = sine(r.rate, 220.0, 0.25, r.frames);
    let mut synth = FolkChordSynthesizer::new(r.rate);
    let playback: Vec<f32> = (0..r.frames).map(|_| synth.next_stereo().0 * 0.5).collect();
    let mut click = vec![0.0_f32; r.frames];
    ClickGenerator::new(ClickConfig {
        sample_rate: r.rate,
        ..ClickConfig::default()
    })
    .process(0, &mut click);

    let (mut engine, mut ctl) = monitor(r.rate);
    let mut s = settings(true);
    s.mode = r.mode;
    ctl.configure(s).map_err(|e| e.to_string())?;
    ctl.set_tilt(r.tilt);
    ctl.set_reverb_level(r.reverb);
    let mut armed = false;
    let mut out = run(&mut engine, &mic, &playback, &click, r.block, |pos, _| {
        let want = pos >= r.arm_at && pos < r.disarm_at;
        if want != armed {
            armed = want;
            ctl.set_armed(MIC, want).map_err(|e| e.to_string())?;
        }
        Ok(())
    })?;
    let cue = out.split_off(2);
    Ok(MonitorAudio { mains: out, cue })
}
