//! Monitor Feedback Safety Latch and headphone cue behaviour.

use tonewood_dsp::{ClickRouting, SampleRate};
use tonewood_kernel::{
    build_monitor, InputKind, LatchReason, MonitorBlock, MonitorConfig, MonitorController,
    MonitorEngine, MonitorError, MonitorSettings, MonitoringMode, OutputRole,
};

const RATE: SampleRate = SampleRate::Hz48000;
/// 5 ms, 250 ms and 20 ms at 48 kHz.
const ENGAGE: usize = 240;
const HOLD: usize = 12_000;
const FADE_IN: usize = 960;

/// Inputs: mic, unknown, line, instrument. Outputs: mains L/R, phones L/R,
/// other, unknown.
const INPUTS: usize = 4;
const OUTPUTS: usize = 6;
const PHONES: [usize; 2] = [2, 3];
const SPEAKERS: [usize; 4] = [0, 1, 4, 5];

fn settings() -> MonitorSettings {
    let mut s = MonitorSettings::new(INPUTS, OUTPUTS);
    s.inputs[0].kind = InputKind::Mic;
    s.inputs[2].kind = InputKind::Line;
    s.inputs[3].kind = InputKind::Instrument;
    s.outputs = vec![
        OutputRole::Mains,
        OutputRole::Mains,
        OutputRole::Headphones,
        OutputRole::Headphones,
        OutputRole::Other,
        OutputRole::Unknown,
    ];
    s
}

fn monitor(max_frames: usize) -> (MonitorEngine, MonitorController) {
    build_monitor(MonitorConfig {
        sample_rate: RATE,
        num_inputs: INPUTS,
        num_outputs: OUTPUTS,
        max_frames,
    })
}

/// Constant sources, which make gains directly readable from the outputs.
#[derive(Clone, Copy)]
struct Levels {
    inputs: [f32; INPUTS],
    playback: [f32; 2],
    click: f32,
}

const QUIET: Levels = Levels {
    inputs: [0.0; INPUTS],
    playback: [0.0; 2],
    click: 0.0,
};
const PLAY: Levels = Levels {
    playback: [0.5, 0.25],
    ..QUIET
};

/// Runs `total` frames in blocks of `block`, returning every output.
fn run(engine: &mut MonitorEngine, levels: Levels, total: usize, block: usize) -> Vec<Vec<f32>> {
    let inputs: Vec<Vec<f32>> = levels.inputs.iter().map(|&v| vec![v; total]).collect();
    let playback: Vec<Vec<f32>> = levels.playback.iter().map(|&v| vec![v; total]).collect();
    let click = vec![levels.click; total];
    let mut out = vec![vec![9.0_f32; total]; OUTPUTS];
    let mut pos = 0;
    while pos < total {
        let n = block.min(total - pos);
        let ins: Vec<&[f32]> = inputs.iter().map(|c| &c[pos..pos + n]).collect();
        let pb: Vec<&[f32]> = playback.iter().map(|c| &c[pos..pos + n]).collect();
        let mut outs: Vec<&mut [f32]> = out.iter_mut().map(|c| &mut c[pos..pos + n]).collect();
        engine.process_block(
            MonitorBlock {
                inputs: &ins,
                playback: &pb,
                click: &click[pos..pos + n],
                cues: &[],
            },
            &mut outs,
            n,
        );
        pos += n;
    }
    out
}

/// Configures and runs until the latch is open and smoothers have settled.
fn open(engine: &mut MonitorEngine, ctl: &mut MonitorController, s: MonitorSettings) {
    ctl.configure(s).expect("configure");
    run(engine, QUIET, 24_000, 64);
}

#[test]
fn silent_and_engaged_until_configured() {
    let (mut engine, mut ctl) = monitor(64);
    let loud = Levels {
        inputs: [0.5; INPUTS],
        playback: [0.5; 2],
        click: 0.5,
    };
    for o in run(&mut engine, loud, 48_000, 64) {
        assert!(o.iter().all(|&s| s == 0.0));
    }
    let status = ctl.status();
    assert!(status.engaged && status.fully_muted);
    assert_eq!(status.reason, LatchReason::NoConfiguration);
    assert_eq!(ctl.set_armed(0, true), Err(MonitorError::NotConfigured));
    assert_eq!(
        ctl.configure(MonitorSettings::new(1, 1)),
        Err(MonitorError::ChannelCountMismatch)
    );
    let mut bad = settings();
    bad.click.cue_gain = f32::NAN;
    assert_eq!(ctl.configure(bad), Err(MonitorError::InvalidClickGain));
    ctl.configure(settings()).expect("configure");
    assert_eq!(
        ctl.set_armed(INPUTS, true),
        Err(MonitorError::ChannelOutOfRange)
    );
}

#[test]
fn engage_hold_and_fade_in_timing_at_any_block_size() {
    for block in [1, 7, 64, 511, 4096] {
        let (mut engine, mut ctl) = monitor(512);
        open(&mut engine, &mut ctl, settings());
        assert_eq!(ctl.status().reason, LatchReason::Open);
        assert_eq!(run(&mut engine, PLAY, 64, 64)[0][0], 0.5);

        ctl.set_armed(0, true).expect("arm");
        let out = run(&mut engine, PLAY, 4096, block);
        for ch in SPEAKERS {
            assert!(out[ch][ENGAGE - 1..].iter().all(|&s| s == 0.0), "{block}");
            assert!(out[ch].windows(2).all(|w| w[1] <= w[0]));
        }
        assert!(out[0][0] > 0.49, "fades rather than cuts");
        assert!(out[PHONES[0]].iter().all(|&s| s == 0.5));
        assert!(out[PHONES[1]].iter().all(|&s| s == 0.25));
        let status = ctl.status();
        assert!(status.engaged && status.fully_muted);
        assert_eq!(status.reason, LatchReason::MicArmed);

        ctl.set_armed(0, false).expect("disarm");
        let out = run(&mut engine, PLAY, HOLD - 1, block);
        assert!(SPEAKERS.iter().all(|&ch| out[ch].iter().all(|&s| s == 0.0)));
        assert_eq!(ctl.status().reason, LatchReason::ReleaseHold);
        assert_eq!(run(&mut engine, PLAY, 1, 1)[0][0], 0.0);
        let out = run(&mut engine, PLAY, FADE_IN / 2, block);
        assert!(out[0][0] > 0.0 && out[0][0] < 0.001);
        assert_eq!(ctl.status().reason, LatchReason::FadingIn);
        assert!(!ctl.status().engaged);
        let out = run(&mut engine, PLAY, FADE_IN, block);
        assert_eq!(out[0][FADE_IN - 1], 0.5);
        assert_eq!(out[1][FADE_IN - 1], 0.25);
        assert_eq!(ctl.status().reason, LatchReason::Open);
    }
}

#[test]
fn rearming_during_hold_or_fade_in_engages_at_once() {
    for released_for in [1, 500, HOLD - 1, HOLD + 1, HOLD + FADE_IN / 2] {
        let (mut engine, mut ctl) = monitor(64);
        open(&mut engine, &mut ctl, settings());
        ctl.set_armed(1, true).expect("arm unknown");
        run(&mut engine, PLAY, 1000, 64);
        assert_eq!(ctl.status().reason, LatchReason::UnknownInputArmed);
        ctl.set_armed(1, false).expect("disarm");
        let before = run(&mut engine, PLAY, released_for, 64);
        ctl.set_armed(0, true).expect("re-arm");
        let out = run(&mut engine, PLAY, ENGAGE * 2, 64);
        let last = before[0][released_for - 1];
        assert!(out[0][0] <= last, "never rises again");
        assert!(out[0][ENGAGE - 1..].iter().all(|&s| s == 0.0));
        // A full hold follows the next release.
        ctl.set_armed(0, false).expect("disarm");
        let out = run(&mut engine, PLAY, HOLD, 64);
        assert!(out[0].iter().all(|&s| s == 0.0));
    }
}

#[test]
fn mic_and_unknown_never_reach_speakers_armed_or_not() {
    let (mut engine, mut ctl) = monitor(64);
    let mut s = settings();
    for input in &mut s.inputs {
        input.monitored = true;
    }
    open(&mut engine, &mut ctl, s);
    let live = Levels {
        inputs: [0.1, 0.2, 0.04, 0.02],
        ..QUIET
    };
    let out = run(&mut engine, live, 4096, 64);
    for ch in SPEAKERS {
        assert!(
            (out[ch][4095] - 0.06).abs() < 1e-6,
            "line + instrument only"
        );
    }
    for ch in PHONES {
        assert!((out[ch][4095] - 0.36).abs() < 1e-6);
    }
    // Re-labelling a line input as a mic removes it from the speakers at once.
    ctl.update(|s| s.inputs[2].kind = InputKind::Mic)
        .expect("relabel");
    let out = run(&mut engine, live, 64, 64);
    for ch in SPEAKERS {
        assert!((out[ch][0] - 0.02).abs() < 1e-6, "{}", out[ch][0]);
    }
}

#[test]
fn outputs_alternate_left_and_right_and_click_follows_routing() {
    let (mut engine, mut ctl) = monitor(64);
    let mut s = settings();
    s.click = ClickRouting {
        to_cue: true,
        to_mains: false,
        cue_gain: 0.5,
        mains_gain: 1.0,
    };
    open(&mut engine, &mut ctl, s);
    let levels = Levels {
        click: 0.25,
        ..PLAY
    };
    let out = run(&mut engine, levels, 64, 64);
    let firsts: Vec<f32> = out.iter().map(|o| o[0]).collect();
    assert_eq!(firsts, [0.5, 0.25, 0.625, 0.375, 0.5, 0.25]);
    ctl.update(|s| s.click.to_mains = true).expect("route");
    let out = run(&mut engine, levels, 4096, 64);
    assert_eq!(out[0][4095], 0.75);
}

#[test]
fn non_finite_samples_never_reach_an_output() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
        let (mut engine, mut ctl) = monitor(64);
        let mut s = settings();
        for input in &mut s.inputs {
            input.monitored = true;
        }
        s.click.to_mains = true;
        open(&mut engine, &mut ctl, s);
        ctl.set_reverb_level(1.0);
        ctl.set_tilt(f32::NAN);
        let poison = Levels {
            inputs: [bad; INPUTS],
            playback: [bad; 2],
            click: bad,
        };
        for o in run(&mut engine, poison, 4096, 64) {
            assert!(o.iter().all(|s| s.is_finite()), "{bad}");
        }
        // Nothing lingers, in the reverb or anywhere else.
        let out = run(&mut engine, PLAY, 48_000 * 10, 512);
        assert_eq!(out[0][48_000 * 10 - 1], 0.5);
        assert_eq!(out[2][48_000 * 10 - 1], 0.5);
    }
}

#[test]
fn tilt_attenuates_one_side_without_zipper_noise_or_boost() {
    let (mut engine, mut ctl) = monitor(64);
    let mut s = settings();
    s.inputs[2].monitored = true;
    open(&mut engine, &mut ctl, s);
    let levels = Levels {
        inputs: [0.0, 0.0, 0.25, 0.0],
        playback: [0.5, 0.5],
        click: 0.0,
    };
    let settle = |engine: &mut MonitorEngine| run(engine, levels, 24_000, 64);
    assert_eq!(settle(&mut engine)[2][23_999], 0.75);
    // (tilt, headphone level)
    for (tilt, expected) in [(-1.0, 0.25), (1.0, 0.5), (-0.5, 0.5), (0.0, 0.75)] {
        let previous = run(&mut engine, levels, 1, 1)[2][0];
        ctl.set_tilt(tilt);
        let out = settle(&mut engine);
        assert_eq!(out[2][23_999], expected, "tilt {tilt}");
        let mut last = previous;
        for &v in &out[2] {
            assert!((v - last).abs() < 0.004, "step {} at tilt {tilt}", v - last);
            assert!((0.25 - 1e-6..=0.75 + 1e-6).contains(&v), "no boost: {v}");
            last = v;
        }
        // The speaker mix is not affected by the cue balance.
        assert_eq!(out[0][23_999], 0.75);
    }
}

/// Noise on the mic, run through two monitors differing only in reverb level.
#[test]
fn reverb_is_headphones_only_adds_no_latency_and_off_is_bit_identical() {
    let noise: Vec<f32> = (0..48_000_u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 9) as f32 / (1 << 23) as f32 - 0.5)
        .collect();
    let render = |level: Option<f32>, mode: MonitoringMode| {
        let (mut engine, mut ctl) = monitor(64);
        let mut s = settings();
        s.inputs[0].monitored = true;
        s.mode = mode;
        ctl.configure(s).expect("configure");
        if let Some(level) = level {
            ctl.set_reverb_level(level);
        }
        let mut out = vec![vec![0.0_f32; noise.len()]; OUTPUTS];
        for (i, chunk) in noise.chunks(64).enumerate() {
            let pos = i * 64;
            let silent = [0.0_f32; 64];
            let ins: [&[f32]; 1] = [chunk];
            let pb: [&[f32]; 1] = [&silent[..chunk.len()]];
            let mut outs: Vec<&mut [f32]> = out
                .iter_mut()
                .map(|c| &mut c[pos..pos + chunk.len()])
                .collect();
            engine.process_block(
                MonitorBlock {
                    inputs: &ins,
                    playback: &pb,
                    click: &[],
                    cues: &[],
                },
                &mut outs,
                chunk.len(),
            );
        }
        out
    };
    let never = render(None, MonitoringMode::Software);
    let off = render(Some(0.0), MonitoringMode::Software);
    let on = render(Some(0.8), MonitoringMode::Software);
    assert_eq!(never, off);
    // Settled dry path: sample-for-sample the input.
    assert_eq!(never[2][24_000..], noise[24_000..]);
    assert_ne!(on[2], off[2]);
    assert_ne!(on[3], on[2], "stereo");
    for ch in SPEAKERS {
        assert!(on[ch].iter().all(|&s| s == 0.0));
    }

    // Hardware direct: no dry signal, but the same wet reverb.
    let hw_off = render(Some(0.0), MonitoringMode::HardwareDirect);
    let hw_on = render(Some(0.8), MonitoringMode::HardwareDirect);
    assert!(hw_off[2].iter().all(|&s| s == 0.0));
    for i in 24_000..noise.len() {
        assert!((hw_on[2][i] - (on[2][i] - off[2][i])).abs() < 1e-6, "{i}");
    }
    assert!(hw_on[2][24_000..].iter().any(|&s| s.abs() > 0.01));
}

#[test]
fn mode_switching_is_click_free_and_status_flags_cuemix_risk() {
    let (mut engine, mut ctl) = monitor(64);
    let mut s = settings();
    s.inputs[2].monitored = true;
    open(&mut engine, &mut ctl, s);
    let levels = Levels {
        inputs: [0.0, 0.0, 0.5, 0.0],
        ..QUIET
    };
    assert_eq!(run(&mut engine, levels, 4096, 64)[2][4095], 0.5);
    assert!(!ctl.status().hardware_direct_mic_risk);

    for (mode, target) in [
        (MonitoringMode::HardwareDirect, 0.0),
        (MonitoringMode::Software, 0.5),
    ] {
        let mut last = run(&mut engine, levels, 1, 1)[2][0];
        ctl.set_mode(mode).expect("mode");
        let out = run(&mut engine, levels, 8192, 64);
        for ch in [0, 2] {
            assert_eq!(out[ch][8191], target);
        }
        for &v in &out[2] {
            assert!((v - last).abs() < 0.005);
            last = v;
        }
    }

    ctl.set_mode(MonitoringMode::HardwareDirect).expect("mode");
    ctl.set_armed(2, true).expect("arm line");
    run(&mut engine, levels, 64, 64);
    assert!(!ctl.status().hardware_direct_mic_risk, "line is safe");
    ctl.set_armed(0, true).expect("arm mic");
    run(&mut engine, levels, 64, 64);
    assert!(ctl.status().hardware_direct_mic_risk);
    ctl.set_mode(MonitoringMode::Software).expect("mode");
    run(&mut engine, levels, 64, 64);
    assert!(!ctl.status().hardware_direct_mic_risk);
}

#[test]
fn a_full_update_queue_is_an_error_and_loses_nothing() {
    let (mut engine, mut ctl) = monitor(64);
    ctl.configure(settings()).expect("configure");
    // The engine is not running, so the queue fills.
    let mut accepted = 0;
    while ctl.set_monitored(2, accepted % 2 == 0).is_ok() {
        accepted += 1;
        assert!(accepted < 100, "queue is bounded");
    }
    let before = ctl.settings().cloned();
    assert_eq!(ctl.set_armed(0, true), Err(MonitorError::Busy));
    assert_eq!(ctl.settings().cloned(), before, "nothing half-applied");
    run(&mut engine, PLAY, 64, 64);
    ctl.set_armed(0, true).expect("retry");
    run(&mut engine, PLAY, 64, 64);
    assert_eq!(ctl.status().reason, LatchReason::MicArmed);
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> usize {
        (self.next() % n) as usize
    }

    fn flip(&mut self) -> bool {
        self.next() & 1 == 0
    }

    fn noise(&mut self, n: usize) -> Vec<f32> {
        (0..n)
            .map(|_| (self.next() >> 40) as f32 / (1 << 23) as f32 - 1.0)
            .collect()
    }
}

fn random_settings(rng: &mut Rng) -> MonitorSettings {
    let kinds = [
        InputKind::Mic,
        InputKind::Instrument,
        InputKind::Line,
        InputKind::Digital,
        InputKind::Unknown,
    ];
    let roles = [
        OutputRole::Mains,
        OutputRole::Headphones,
        OutputRole::Other,
        OutputRole::Unknown,
    ];
    let mut s = MonitorSettings::new(INPUTS, OUTPUTS);
    for input in &mut s.inputs {
        input.kind = kinds[rng.below(5)];
        input.armed = rng.below(5) == 0;
        input.monitored = rng.flip();
    }
    for output in &mut s.outputs {
        *output = roles[rng.below(4)];
    }
    if rng.flip() {
        s.mode = MonitoringMode::HardwareDirect;
    }
    s.click.to_mains = rng.flip();
    s
}

/// Two monitors get the same updates and audio, except that the second hears
/// silence on every Mic/Unknown input. Every non-headphone output must be
/// bit-identical between them (nothing of a microphone is in it), and exactly
/// zero whenever the latch has to be closed.
#[test]
fn randomized_latch_never_leaks_a_mic_and_reaches_exact_zero() {
    let mut zero_checked = 0_usize;
    let mut open_heard = 0_usize;
    for seed in 1..=20_u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let (mut heard, mut heard_ctl) = monitor(256);
        let (mut muted, mut muted_ctl) = monitor(256);
        let mut current: Option<MonitorSettings> = None;
        // Samples the engage condition has been true, and samples of hold
        // still owed after it.
        let mut engaged_for = 0_usize;
        let mut hold_left = 0_usize;
        for step in 0..600 {
            if step == 3 || (step > 3 && rng.below(12) == 0) {
                let next = match &current {
                    // Mostly small edits: arm or disarm one input.
                    Some(s) if rng.below(3) > 0 => {
                        let mut s = s.clone();
                        let ch = rng.below(INPUTS as u64);
                        s.inputs[ch].armed = !s.inputs[ch].armed;
                        s
                    }
                    _ => random_settings(&mut rng),
                };
                heard_ctl.configure(next.clone()).expect("configure");
                muted_ctl.configure(next.clone()).expect("configure");
                current = Some(next);
                heard_ctl.set_reverb_level(rng.below(3) as f32 / 2.0);
                heard_ctl.set_tilt(rng.below(5) as f32 / 2.0 - 1.0);
            }
            let n = match rng.below(4) {
                0 => 1 + rng.below(8),
                1 => 64,
                2 => 1 + rng.below(600),
                _ => 1 + rng.below(2000),
            };
            let inputs: Vec<Vec<f32>> = (0..INPUTS).map(|_| rng.noise(n)).collect();
            let playback: Vec<Vec<f32>> = (0..2).map(|_| rng.noise(n)).collect();
            let click = rng.noise(n);
            let silent: Vec<Vec<f32>> = inputs
                .iter()
                .enumerate()
                .map(|(ch, x)| match &current {
                    Some(s) if !s.inputs[ch].kind.can_feed_back() => x.clone(),
                    _ => vec![0.0; n],
                })
                .collect();
            let render = |engine: &mut MonitorEngine, source: &[Vec<f32>]| {
                let ins: Vec<&[f32]> = source.iter().map(Vec::as_slice).collect();
                let pb: Vec<&[f32]> = playback.iter().map(Vec::as_slice).collect();
                let mut out = vec![vec![7.0_f32; n]; OUTPUTS];
                let mut outs: Vec<&mut [f32]> = out.iter_mut().map(Vec::as_mut_slice).collect();
                let block = MonitorBlock {
                    inputs: &ins,
                    playback: &pb,
                    click: &click,
                    cues: &[],
                };
                engine.process_block(block, &mut outs, n);
                out
            };
            let a = render(&mut heard, &inputs);
            let b = render(&mut muted, &silent);

            let engaged = current.as_ref().map_or(true, |s| {
                s.inputs.iter().any(|i| i.armed && i.kind.can_feed_back())
            });
            assert_eq!(heard_ctl.status().engaged, engaged, "seed {seed}");
            for f in 0..n {
                // Closed after 5 ms of engagement, and for the 250 ms hold
                // that follows one long enough to have closed.
                let mut holding = false;
                if engaged {
                    engaged_for += 1;
                    hold_left = if engaged_for >= ENGAGE { HOLD } else { 0 };
                } else {
                    engaged_for = 0;
                    holding = hold_left > 0;
                    hold_left = hold_left.saturating_sub(1);
                }
                for ch in 0..OUTPUTS {
                    assert!(a[ch][f].is_finite());
                    let Some(s) = &current else {
                        assert_eq!(a[ch][f], 0.0, "unconfigured");
                        continue;
                    };
                    if s.outputs[ch] == OutputRole::Headphones {
                        continue;
                    }
                    assert_eq!(
                        a[ch][f].to_bits(),
                        b[ch][f].to_bits(),
                        "seed {seed} step {step} ch {ch}: mic in a speaker feed"
                    );
                    if engaged_for >= ENGAGE || holding {
                        assert_eq!(a[ch][f], 0.0, "seed {seed} step {step}");
                        zero_checked += 1;
                    } else if a[ch][f] != 0.0 {
                        open_heard += 1;
                    }
                }
            }
        }
    }
    assert!(zero_checked > 1_000_000, "{zero_checked}");
    assert!(open_heard > 1_000_000, "{open_heard}");
}

/// Arms from another thread while the audio thread runs: every published arm
/// state is seen whole, and the last one wins.
#[test]
fn arming_from_another_thread_is_never_lost() {
    let (mut engine, mut ctl) = monitor(64);
    let mut first = settings();
    first.inputs[0].armed = true;
    ctl.configure(first).expect("configure");
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = std::sync::Arc::clone(&done);
    let ui = std::thread::spawn(move || {
        for i in 0..2_000 {
            let mic = i % 2 == 0;
            // Exactly one of the two is armed in every published snapshot.
            loop {
                let sent = ctl.update(|s| {
                    s.inputs[0].armed = mic;
                    s.inputs[1].armed = !mic;
                });
                match sent {
                    Ok(()) => break,
                    Err(MonitorError::Busy) => std::thread::yield_now(),
                    Err(e) => panic!("{e}"),
                }
            }
        }
        flag.store(true, std::sync::atomic::Ordering::Release);
        ctl
    });
    // No snapshot disarms both, so the speakers must never open.
    while !done.load(std::sync::atomic::Ordering::Acquire) {
        let out = run(&mut engine, PLAY, 64, 64);
        assert!(out[0].iter().all(|&s| s == 0.0));
        assert_eq!(out[2][63], 0.5);
    }
    let ctl = ui.join().expect("ui");
    run(&mut engine, PLAY, 64, 64);
    assert_eq!(ctl.status().reason, LatchReason::UnknownInputArmed);
}
