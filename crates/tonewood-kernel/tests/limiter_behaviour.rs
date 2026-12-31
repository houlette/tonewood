//! The headphone peak limiter as the monitor engine applies it.

use tonewood_dsp::{ClickRouting, SampleRate};
use tonewood_kernel::{
    build_monitor, InputKind, MonitorBlock, MonitorConfig, MonitorSettings, OutputRole,
    HEADPHONE_CEILING,
};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn sample(&mut self, scale: f32) -> f32 {
        ((self.next() % 20_001) as f32 / 10_000.0 - 1.0) * scale
    }
}

#[test]
fn headphones_never_exceed_the_ceiling_and_speakers_are_not_limited() {
    let mut speaker_peak = 0.0_f32;
    let mut phone_peak = 0.0_f32;
    for seed in 1..=8_u64 {
        let mut rng = Rng(seed * 0x9e37_79b9);
        let (mut engine, mut ctl) = build_monitor(MonitorConfig {
            sample_rate: SampleRate::Hz48000,
            num_inputs: 2,
            num_outputs: 4,
            max_frames: 128,
        });
        let mut settings = MonitorSettings::new(2, 4);
        for input in &mut settings.inputs {
            input.kind = InputKind::Line;
            input.monitored = true;
        }
        settings.outputs = vec![
            OutputRole::Mains,
            OutputRole::Mains,
            OutputRole::Headphones,
            OutputRole::Headphones,
        ];
        settings.click = ClickRouting {
            cue_gain: 4.0,
            ..ClickRouting::default()
        };
        ctl.configure(settings).expect("configure");
        ctl.set_reverb_level((seed % 3) as f32 / 2.0);
        for _ in 0..1_500 {
            let n = 1 + (rng.next() % 300) as usize;
            let scale = [0.1, 1.0, 8.0, f32::MAX][(rng.next() % 4) as usize];
            let mut signal = || (0..n).map(|_| rng.sample(scale)).collect::<Vec<_>>();
            let (a, b, l, r, click) = (signal(), signal(), signal(), signal(), signal());
            let mut out = vec![vec![0.0_f32; n]; 4];
            let mut outs: Vec<&mut [f32]> = out.iter_mut().map(|c| &mut c[..]).collect();
            engine.process_block(
                MonitorBlock {
                    inputs: &[&a, &b],
                    playback: &[&l, &r],
                    click: &click,
                    cues: &[],
                },
                &mut outs,
                n,
            );
            for &s in out[2].iter().chain(&out[3]) {
                assert!(s.abs() <= HEADPHONE_CEILING, "{s}");
                phone_peak = phone_peak.max(s.abs());
            }
            for &s in out[0].iter().chain(&out[1]) {
                speaker_peak = speaker_peak.max(s.abs());
            }
        }
    }
    assert_eq!(phone_peak, HEADPHONE_CEILING);
    assert!(speaker_peak > 1.0, "{speaker_peak}");
}
