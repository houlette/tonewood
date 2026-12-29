//! The channel EQ as its users hear it.

use std::f64::consts::TAU;

use tonewood_dsp::verify::linear_to_dbfs;
use tonewood_dsp::{
    compute_null_report, Band, BandKind, Dynamics, ParametricEq, Placement, SampleRate,
    MAX_EQ_BANDS,
};

const RATE: SampleRate = SampleRate::Hz48000;

const KINDS: [BandKind; 7] = [
    BandKind::Bell,
    BandKind::LowShelf,
    BandKind::HighShelf,
    BandKind::Tilt,
    BandKind::Notch,
    BandKind::LowCut { slope: 48 },
    BandKind::HighCut { slope: 96 },
];

struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn between(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.next()
    }

    fn noise(&mut self, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|_| self.between(-0.5, 0.5) as f32)
            .collect()
    }
}

fn tone(hz: f64, level: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| (level * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn eq_with(bands: &[Band], rate: SampleRate) -> ParametricEq {
    let mut eq = ParametricEq::new(rate);
    for (i, band) in bands.iter().enumerate() {
        eq.set_band(i, *band);
    }
    eq.reset();
    eq
}

fn run(eq: &mut ParametricEq, left: &[f32], right: &[f32]) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (left.to_vec(), right.to_vec());
    eq.process(&mut l, &mut r);
    [l, r]
}

/// Amplitude of the part of `audio` at `hz`, in dBFS.
fn level_at(audio: &[f32], hz: f64, rate: SampleRate) -> f64 {
    let (mut re, mut im, mut total) = (0.0, 0.0, 0.0);
    for (i, &x) in audio.iter().enumerate() {
        let t = i as f64 / audio.len() as f64;
        let window = 0.5 - 0.5 * (TAU * t).cos();
        let angle = TAU * hz * i as f64 / rate.as_f64();
        re += window * f64::from(x) * angle.cos();
        im += window * f64::from(x) * angle.sin();
        total += window;
    }
    linear_to_dbfs(2.0 * re.hypot(im) / total)
}

fn bits(audio: &[f32]) -> Vec<u32> {
    audio.iter().map(|x| x.to_bits()).collect()
}

#[test]
fn tones_come_out_as_loud_as_the_drawn_curve_says() {
    for rate in SampleRate::ALL {
        for kind in KINDS {
            for hz in [90.0, 2500.0, 11_000.0] {
                let band = Band::new(kind, hz, -9.0, 1.2);
                for ratio in [0.5, 0.9, 1.3, 1.8] {
                    let at = hz * ratio;
                    let want = band.response_db(at, 0.0, rate);
                    if want < -80.0 {
                        continue;
                    }
                    let x = tone(at, 0.5, rate.as_hz() as usize, rate);
                    let [out, _] = run(&mut eq_with(&[band], rate), &x, &x);
                    let half = x.len() / 2;
                    let got = level_at(&out[half..], at, rate) - level_at(&x[half..], at, rate);
                    assert!((got - want).abs() < 0.01, "{band:?} at {at}: {got} {want}");
                }
            }
        }
    }
}

#[test]
fn cuts_have_their_slope_and_are_3_db_down_at_their_frequency() {
    for slope in (12..=96).step_by(12) {
        let order = f64::from(slope) / 6.0;
        for rate in SampleRate::ALL {
            let q = std::f64::consts::FRAC_1_SQRT_2;
            let low = Band::new(BandKind::LowCut { slope }, 400.0, 0.0, q);
            let high = Band::new(BandKind::HighCut { slope }, 400.0, 0.0, q);
            for (band, octave_out) in [(low, 200.0), (high, 800.0)] {
                let corner = band.response_db(400.0, 0.0, rate);
                assert!((corner + 3.01).abs() < 0.01, "{band:?}: {corner}");
                let want = -10.0 * (1.0 + 4.0_f64.powf(order)).log10();
                let got = band.response_db(octave_out, 0.0, rate);
                assert!((got - want).abs() < 0.05, "{band:?}: {got} not {want}");
            }
        }
    }
}

#[test]
fn off_or_at_0_db_or_resting_it_changes_no_bit() {
    let mut random = Random(7);
    let (mut l, r) = (random.noise(20_000), random.noise(20_000));
    l[100] = -0.0;
    let still = Dynamics {
        threshold_db: 6.0,
        ratio: 4.0,
        range_db: -12.0,
        attack_ms: 1.0,
        release_ms: 50.0,
    };
    for placement in [Placement::Stereo, Placement::Mid, Placement::Side] {
        let bands: Vec<Band> = (0..MAX_EQ_BANDS)
            .map(|i| Band {
                on: i % 3 != 0,
                placement,
                gain_db: if i % 3 == 0 { 12.0 } else { 0.0 },
                dynamics: (i % 2 == 0).then_some(still),
                ..Band::new(KINDS[i % 4], 50.0 * 1.6_f64.powi(i as i32), 0.0, 1.0)
            })
            .collect();
        let [a, b] = run(&mut eq_with(&bands, RATE), &l, &r);
        assert!(
            bits(&a) == bits(&l) && bits(&b) == bits(&r),
            "{placement:?}"
        );
    }
}

#[test]
fn a_boost_and_the_same_cut_cancel() {
    let mut random = Random(3);
    let x = random.noise(48_000);
    for rate in SampleRate::ALL {
        for kind in [
            BandKind::Bell,
            BandKind::LowShelf,
            BandKind::HighShelf,
            BandKind::Tilt,
        ] {
            for hz in [30.0, 1000.0, 15_000.0] {
                let band = |db| Band::new(kind, hz, db, 0.9);
                let [out, _] = run(&mut eq_with(&[band(12.0), band(-12.0)], rate), &x, &x);
                let null = compute_null_report(&out, &x);
                assert!(null.passes_gate(-130.0), "{kind:?} {hz}: {null:?}");
            }
        }
    }
}

#[test]
fn mid_and_side_bands_leave_the_other_alone() {
    let mut random = Random(5);
    let x = random.noise(9600);
    let inverted: Vec<f32> = x.iter().map(|x| -x).collect();
    let band = |placement| Band {
        placement,
        ..Band::new(BandKind::Bell, 900.0, -12.0, 1.0)
    };
    let [stereo, _] = run(&mut eq_with(&[band(Placement::Stereo)], RATE), &x, &x);
    // (placement, its own right side, the other's)
    for (placement, own, other) in [
        (Placement::Mid, &x, &inverted),
        (Placement::Side, &inverted, &x),
    ] {
        let mut eq = eq_with(&[band(placement)], RATE);
        let [l, r] = run(&mut eq, &x, other);
        assert!(l == x && r == *other, "{placement:?}");
        eq.reset();
        let [l, r] = run(&mut eq, &x, own);
        assert!(compute_null_report(&l, &stereo).passes_gate(-130.0));
        let back: Vec<f32> = r.iter().zip(own).map(|(r, x)| r * x.signum()).collect();
        let want: Vec<f32> = l.iter().zip(&x).map(|(l, x)| l * x.signum()).collect();
        assert!(compute_null_report(&back, &want).passes_gate(-130.0));
    }
}

#[test]
fn dynamics_follow_their_transfer_curve() {
    let compress = Dynamics {
        threshold_db: -30.0,
        ratio: 4.0,
        range_db: -12.0,
        attack_ms: 5.0,
        release_ms: 60.0,
    };
    let expand = Dynamics {
        range_db: 6.0,
        ratio: 2.0,
        ..compress
    };
    let mut worst = 0.0_f64;
    for rate in [SampleRate::Hz44100, SampleRate::Hz96000] {
        for (kind, hz) in [
            (BandKind::Bell, 60.0),
            (BandKind::Bell, 1000.0),
            (BandKind::Bell, 7000.0),
        ] {
            for dynamics in [compress, expand] {
                let band = Band {
                    dynamics: Some(dynamics),
                    ..Band::new(kind, hz, 2.0, 1.5)
                };
                for level in [-50.0, -34.0, -30.0, -26.0, -20.0, -10.0] {
                    let over: f64 = level + 30.0;
                    let knee = if over <= -3.0 {
                        0.0
                    } else if over < 3.0 {
                        (over + 3.0).powi(2) / 12.0
                    } else {
                        over
                    };
                    let moved = knee * (1.0 - 1.0 / dynamics.ratio);
                    let moved = moved.min(dynamics.range_db.abs()) * dynamics.range_db.signum();
                    let x = tone(hz, 10.0_f64.powf(level / 20.0), rate.as_hz() as usize, rate);
                    let mut eq = eq_with(&[band], rate);
                    let [out, _] = run(&mut eq, &x, &x);
                    let got = level_at(&out[x.len() / 2..], hz, rate);
                    let want = level + 2.0 + moved;
                    worst = worst.max((got - want).abs());
                    // Half waves show in the level of the lowest notes.
                    let most = if hz < 100.0 { 0.25 } else { 0.1 };
                    assert!((got - want).abs() < most, "{band:?} {level}: {got} {want}");
                    assert!((eq.dynamic_offset_db(0) - moved).abs() < 0.3);
                }
            }
        }
    }
    println!("within {worst:.3} dB");
}

#[test]
fn dynamics_listen_to_their_own_range_and_let_go_completely() {
    let band = Band {
        dynamics: Some(Dynamics {
            threshold_db: -40.0,
            ratio: 10.0,
            range_db: -12.0,
            attack_ms: 2.0,
            release_ms: 50.0,
        }),
        ..Band::new(BandKind::Bell, 3000.0, 0.0, 4.0)
    };
    let mut eq = eq_with(&[band], RATE);
    // Loud, but five octaves below.
    let away = tone(90.0, 0.5, 24_000, RATE);
    assert!(run(&mut eq, &away, &away)[0] == away);
    let inside = tone(3000.0, 0.5, 24_000, RATE);
    let [out, _] = run(&mut eq, &inside, &inside);
    let turned = level_at(&out[12_000..], 3000.0, RATE) - level_at(&inside[12_000..], 3000.0, RATE);
    assert!((turned + 12.0).abs() < 0.05, "{turned}");
    let [out, _] = run(&mut eq, &away, &away);
    assert!(out[..100] != away[..100]);
    run(&mut eq, &[0.0; 24_000], &[0.0; 24_000]);
    assert_eq!(eq.dynamic_offset_db(0), 0.0);
    assert!(run(&mut eq, &away, &away)[0] == away, "never let go");
}

/// Something for every band to do, changing all the time.
fn anything(random: &mut Random) -> Band {
    let dynamics = Dynamics {
        threshold_db: random.between(-60.0, 0.0),
        ratio: random.between(1.0, 20.0),
        range_db: random.between(-30.0, 30.0),
        attack_ms: random.between(0.1, 30.0),
        release_ms: random.between(1.0, 300.0),
    };
    let placements = [Placement::Stereo, Placement::Mid, Placement::Side];
    Band {
        on: random.next() < 0.8,
        placement: placements[(random.next() * 3.0) as usize],
        dynamics: (random.next() < 0.5).then_some(dynamics),
        ..Band::new(
            KINDS[(random.next() * 7.0) as usize],
            10.0 * 2000.0_f64.powf(random.next()),
            random.between(-30.0, 12.0),
            0.1 * 400.0_f64.powf(random.next()),
        )
    }
}

#[test]
fn block_size_does_not_matter_even_while_everything_changes() {
    const FRAMES: usize = 24_000;
    let mut random = Random(11);
    let (l, r) = (random.noise(FRAMES), random.noise(FRAMES));
    let mut at = 0;
    let mut changes = Vec::new();
    while at < FRAMES {
        let solo = (random.next() < 0.1).then_some((random.next() * 3.0) as usize);
        changes.push((
            at,
            (random.next() * 4.0) as usize,
            anything(&mut random),
            solo,
        ));
        at += (random.next() * 700.0) as usize;
    }
    let mut want: Option<[Vec<f32>; 2]> = None;
    for block in [FRAMES, 1, 63, 512] {
        let mut eq = ParametricEq::new(RATE);
        let mut out = [l.clone(), r.clone()];
        let mut from = 0;
        for i in 0..=changes.len() {
            let to = changes.get(i).map_or(FRAMES, |c| c.0);
            let [a, b] = &mut out;
            let blocks = a[from..to]
                .chunks_mut(block)
                .zip(b[from..to].chunks_mut(block));
            blocks.for_each(|(a, b)| eq.process(a, b));
            if let Some((_, index, band, solo)) = changes.get(i) {
                eq.set_band(*index, *band);
                eq.set_solo(*solo);
            }
            from = to;
        }
        let want = want.get_or_insert_with(|| out.clone());
        assert!(*want == out, "blocks of {block}");
    }
}

/// The most that anything is heard above 4 kHz, where the test tone has
/// nothing, in dBFS.
fn clicks(audio: &[f32]) -> f64 {
    let cut = Band::new(BandKind::LowCut { slope: 96 }, 4000.0, 0.0, 0.707);
    let [high, _] = run(&mut eq_with(&[cut], RATE), audio, audio);
    // The filter itself starts with a click.
    linear_to_dbfs(
        high[4800..]
            .iter()
            .fold(0.0, |p, x| p.max(f64::from(x.abs()))),
    )
}

#[test]
fn no_change_makes_a_click() {
    let x = tone(200.0, 0.5, 48_000, RATE);
    let bell = Band::new(BandKind::Bell, 200.0, -12.0, 1.0);
    let changes = [
        (
            "gain",
            bell,
            Band {
                gain_db: 12.0,
                ..bell
            },
        ),
        ("frequency", bell, Band { hz: 4000.0, ..bell }),
        ("width", bell, Band { q: 10.0, ..bell }),
        ("off", bell, Band { on: false, ..bell }),
        (
            "from 0 dB",
            Band {
                gain_db: 0.0,
                ..bell
            },
            bell,
        ),
        (
            "kind",
            bell,
            Band {
                kind: BandKind::LowShelf,
                ..bell
            },
        ),
        (
            "placement",
            bell,
            Band {
                placement: Placement::Side,
                ..bell
            },
        ),
    ];
    for (what, from, to) in changes {
        let mut eq = eq_with(&[from], RATE);
        let (mut l, mut r) = (x.clone(), x.clone());
        // At the crest, where a jump is largest; back and forth.
        for (i, (l, r)) in l.chunks_mut(12_060).zip(r.chunks_mut(12_060)).enumerate() {
            eq.set_band(0, if i % 2 == 0 { from } else { to });
            eq.process(l, r);
        }
        let heard = clicks(&l);
        println!("{what}: {heard:.1} dBFS");
        assert!(heard < -65.0, "{what}: {heard} dBFS");
    }
}

#[test]
fn solo_leaves_only_what_the_band_is_about() {
    let bell = Band {
        placement: Placement::Mid,
        ..Band::new(BandKind::Bell, 1000.0, 6.0, 2.0)
    };
    let mut eq = eq_with(
        &[
            bell,
            Band::new(BandKind::LowCut { slope: 24 }, 100.0, 0.0, 0.7),
        ],
        RATE,
    );
    let heard = |eq: &mut ParametricEq, hz: f64| {
        let x = tone(hz, 0.5, 48_000, RATE);
        let [l, r] = run(eq, &x, &x);
        assert!(l == r);
        level_at(&l[24_000..], hz, RATE) - level_at(&x[24_000..], hz, RATE)
    };
    eq.set_solo(Some(0));
    assert!((heard(&mut eq, 1000.0) - 6.0).abs() < 0.05);
    assert!(heard(&mut eq, 100.0) < -20.0);
    // It follows the band.
    eq.set_band(
        0,
        Band {
            hz: 100.0,
            gain_db: 0.0,
            ..bell
        },
    );
    assert!(heard(&mut eq, 1000.0) < -20.0);
    // A low cut's region is what lies below it.
    eq.set_solo(Some(1));
    assert!(heard(&mut eq, 3000.0) < -50.0);
    eq.set_solo(None);
    assert!(heard(&mut eq, 3000.0).abs() < 0.2);
    eq.set_solo(Some(99));
    assert!(heard(&mut eq, 3000.0).abs() < 0.2);
}

#[test]
fn it_survives_wild_changes_and_bad_input() {
    let mut random = Random(23);
    let mut eq = ParametricEq::new(SampleRate::Hz44100);
    for _ in 0..3000 {
        eq.set_band((random.next() * 13.0) as usize, anything(&mut random));
        let mut l = random.noise(100);
        let mut r = random.noise(100);
        if random.next() < 0.1 {
            l[3] = f32::NAN;
            r[50] = f32::INFINITY;
        }
        eq.process(&mut l, &mut r);
        // Resonant boosts pile up, but nothing runs away.
        let fine = |x: &f32| x.is_finite() && x.abs() < 1.0e9;
        assert!(l.iter().chain(&r).all(fine));
    }
    let nonsense = Band {
        hz: f64::NAN,
        gain_db: f64::INFINITY,
        q: f64::NAN,
        ..Band::new(BandKind::LowCut { slope: 255 }, 0.0, 0.0, 0.0)
    };
    eq.set_band(0, nonsense);
    let kept = eq.band(0).unwrap();
    assert_eq!((kept.hz, kept.gain_db), (1000.0, 30.0));
    assert_eq!(kept.kind, BandKind::LowCut { slope: 96 });
    for i in 0..MAX_EQ_BANDS {
        eq.set_band(i, Band::default());
    }
    eq.process(&mut [0.0; 44_100], &mut [0.0; 44_100]);
    let x = random.noise(1000);
    assert!(run(&mut eq, &x, &x)[0] == x, "something was left");
}

/// A measurement, not a check.
#[test]
#[ignore]
fn time_per_second_of_audio() {
    let mut random = Random(1);
    let x = random.noise(480_000);
    let bell = Band::new(BandKind::Bell, 300.0, 3.0, 1.0);
    let dynamic = Band {
        dynamics: Some(Dynamics {
            threshold_db: -40.0,
            ratio: 3.0,
            range_db: -12.0,
            attack_ms: 5.0,
            release_ms: 80.0,
        }),
        ..bell
    };
    for (what, bands) in [
        ("off", vec![]),
        ("4 bells", vec![bell; 4]),
        ("12 bells", vec![bell; 12]),
        ("12 dynamic bells", vec![dynamic; 12]),
    ] {
        let mut eq = eq_with(&bands, RATE);
        let (mut l, mut r) = (x.clone(), x.clone());
        let start = std::time::Instant::now();
        for (l, r) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
            eq.process(l, r);
        }
        let share = start.elapsed().as_secs_f64() / 10.0 * 100.0;
        println!("{what}: {share:.3}% of a core at 48 kHz");
    }
}
