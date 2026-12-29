//! The spectrum analyzer as its users see it.

use std::f64::consts::TAU;

use tonewood_dsp::{
    spectrum_hz, Averaging, Band, BandKind, ParametricEq, SampleRate, Spectrum, SpectrumAnalyzer,
    SPECTRUM_POINTS,
};

const RATE: SampleRate = SampleRate::Hz48000;

fn tone(hz: f64, level: f64, frames: usize, rate: SampleRate) -> Vec<f32> {
    (0..frames)
        .map(|i| (level * (TAU * hz * i as f64 / rate.as_f64()).sin()) as f32)
        .collect()
}

fn noise(frames: usize) -> Vec<f32> {
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    (0..frames)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 11) as f64 / (1_u64 << 53) as f64 - 0.5) as f32
        })
        .collect()
}

fn whole(left: &[f32], right: &[f32], rate: SampleRate) -> Spectrum {
    let mut analyzer = SpectrumAnalyzer::new(rate);
    analyzer.set_averaging(Averaging::Everything);
    analyzer.process(left, right);
    analyzer.spectrum().clone()
}

fn point_near(hz: f64) -> usize {
    let far = |i: &usize| (spectrum_hz(*i) / hz).ln().abs();
    (0..SPECTRUM_POINTS)
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap()
}

fn loudest(s: &Spectrum) -> usize {
    (0..SPECTRUM_POINTS)
        .max_by(|&a, &b| s.db(a).total_cmp(&s.db(b)))
        .unwrap()
}

#[test]
fn a_tone_reads_its_level_wherever_it_is() {
    for rate in SampleRate::ALL {
        let mut hz = 25.0;
        while hz < 19_500.0 {
            let x = tone(hz, 0.25, 20_000, rate);
            let s = whole(&x, &x, rate);
            let db = s.db(point_near(hz));
            assert!((db + 12.04).abs() < 0.1, "{hz:.0} Hz at {rate:?}: {db:.2}");
            // An octave away there is nothing, once the window can tell.
            if hz > 60.0 {
                let away = s.db(point_near(hz / 2.0));
                assert!(away < -70.0, "{hz:.0} Hz at {rate:?}: {away:.1} below");
            }
            hz *= 1.37;
        }
    }
}

#[test]
fn sides_add_up_as_power() {
    let (a, silent) = (tone(1000.0, 0.5, 20_000, RATE), vec![0.0; 20_000]);
    let negative: Vec<f32> = a.iter().map(|x| -x).collect();
    let at = point_near(1000.0);
    let both = whole(&a, &a, RATE).db(at);
    assert!((whole(&a, &silent, RATE).db(at) - both + 3.01).abs() < 0.01);
    assert!((whole(&silent, &a, RATE).db(at) - both + 3.01).abs() < 0.01);
    // Out of phase it would vanish from a mono sum, but not from here.
    assert!((whole(&a, &negative, RATE).db(at) - both).abs() < 1e-6);
}

#[test]
fn white_noise_rises_three_db_per_octave() {
    let x = noise(48_000 * 20);
    let s = whole(&x, &x, RATE);
    // Averages out what is random in single points.
    let around = |hz: f64| {
        let i = point_near(hz);
        (i - 6..=i + 6).map(|i| s.db(i)).sum::<f64>() / 13.0
    };
    // A sixth of an octave of 24 kHz, relative to a full-scale sine.
    let share = 1000.0 * (2.0_f64.powf(1.0 / 12.0) - 2.0_f64.powf(-1.0 / 12.0)) / 24_000.0;
    let want = 10.0 * (2.0 / 12.0 * share).log10();
    assert!((around(1000.0) - want).abs() < 0.2, "{}", around(1000.0));
    for hz in [500.0, 1000.0, 2000.0, 4000.0, 8000.0] {
        let step = around(2.0 * hz) - around(hz);
        assert!((step - 3.01).abs() < 0.3, "{step:.2} dB above {hz} Hz");
    }
}

#[test]
fn before_and_after_differ_by_the_curve_of_the_eq() {
    let bands = [
        Band::new(BandKind::Bell, 1200.0, 9.0, 1.0),
        Band::new(BandKind::HighShelf, 6000.0, -8.0, 0.7),
    ];
    for rate in SampleRate::ALL {
        let before = noise(rate.as_hz() as usize * 6);
        let mut eq = ParametricEq::new(rate);
        bands
            .iter()
            .enumerate()
            .for_each(|(i, b)| eq.set_band(i, *b));
        eq.reset();
        let (mut l, mut r) = (before.clone(), before.clone());
        eq.process(&mut l, &mut r);
        let before = whole(&before, &before, rate);
        let after = whole(&l, &r, rate);
        for i in point_near(100.0)..SPECTRUM_POINTS {
            let hz = spectrum_hz(i);
            let want: f64 = bands.iter().map(|b| b.response_db(hz, 0.0, rate)).sum();
            let got = after.db(i) - before.db(i);
            assert!(
                (got - want).abs() < 0.3,
                "{hz:.0} Hz: {got:.2} not {want:.2}"
            );
        }
    }
}

#[test]
fn blocks_do_not_matter() {
    let (l, r) = (noise(30_000), tone(700.0, 0.3, 30_000, RATE));
    let mut one = SpectrumAnalyzer::new(RATE);
    one.process(&l, &r);
    for size in [1, 64, 1000] {
        let mut other = SpectrumAnalyzer::new(RATE);
        for (l, r) in l.chunks(size).zip(r.chunks(size)) {
            other.process(l, r);
        }
        assert_eq!(one.spectrum(), other.spectrum(), "{size}");
    }
}

#[test]
fn a_sound_shows_at_once_and_fades_away() {
    let x = tone(1000.0, 0.5, 48_000, RATE);
    let at = point_near(1000.0);
    let mut a = SpectrumAnalyzer::new(RATE);
    let silent = vec![0.0; 48_000];
    a.process(&silent, &silent);
    a.process(&x[..9600], &x[..9600]);
    assert!(a.spectrum().db(at) > -12.0, "{}", a.spectrum().db(at));
    a.process(&x, &x);
    assert!((a.spectrum().db(at) + 6.02).abs() < 0.05);
    // Past the window, 29 dB a second.
    a.process(&silent[..9600], &silent[..9600]);
    let early = a.spectrum().db(at);
    a.process(&silent[..24_000], &silent[..24_000]);
    let fall = early - a.spectrum().db(at);
    assert!((13.5..15.5).contains(&fall), "{fall}");
    for _ in 0..10 {
        a.process(&silent, &silent);
    }
    assert_eq!(a.spectrum(), &Spectrum::SILENT);
}

#[test]
fn bad_input_and_an_offset_leave_no_mark() {
    let mut a = SpectrumAnalyzer::new(RATE);
    let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0].repeat(5000);
    a.process(&bad, &bad);
    assert_eq!(a.spectrum(), &Spectrum::SILENT);
    let offset = vec![0.5; 20_000];
    a.process(&offset, &offset);
    a.reset();
    a.process(&offset, &offset);
    let most = a.spectrum().db(loudest(a.spectrum()));
    assert!(most < -100.0, "{most:.1}");
}

#[test]
fn a_louder_part_hides_a_quieter_one_nearby() {
    let part = |hz: f64, level: f64| {
        let x = tone(hz, level, 20_000, RATE);
        whole(&x, &x, RATE)
    };
    let at = point_near(1000.0);
    let quiet = part(1000.0, 0.02);
    let hidden = |other: &Spectrum| quiet.hidden_by(other)[at];
    // 20 dB louder at the same frequency: 14 dB past the 6 dB it takes.
    assert!((hidden(&part(1000.0, 0.2)) - 14.0).abs() < 0.1);
    assert_eq!(hidden(&part(1000.0, 0.02)), 0.0);
    assert_eq!(hidden(&Spectrum::SILENT), 0.0);
    // It reaches further up than down, and not far.
    let from_below = hidden(&part(850.0, 0.2));
    let from_above = hidden(&part(1170.0, 0.2));
    assert!(from_below > 0.0 && from_below < 14.0, "{from_below}");
    assert!(from_above < from_below, "{from_above}");
    assert_eq!(hidden(&part(200.0, 0.2)), 0.0);
    assert_eq!(hidden(&part(5000.0, 0.2)), 0.0);
    // The louder part is clear of the quieter one.
    assert_eq!(part(1000.0, 0.2).hidden_by(&quiet), [0.0; SPECTRUM_POINTS]);
    // Two parts together hide more than either.
    let mut two = part(1000.0, 0.2);
    two.add(&part(1000.0, 0.2));
    assert!((hidden(&two) - 17.0).abs() < 0.1);
    // Where a part has nothing, nothing of it is hidden.
    let hides = quiet.hidden_by(&part(4000.0, 0.9));
    assert_eq!(hides, [0.0; SPECTRUM_POINTS]);
}
