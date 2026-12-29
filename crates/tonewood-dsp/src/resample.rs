//! Converts a short recording, such as an impulse response, to another sample
//! rate. Not for the audio thread: it allocates, and takes its time.

use std::f64::consts::PI;

use crate::spectrum::fft::{Complex, Fft};
use crate::true_peak::bessel_i0;
use crate::SampleRate;

/// How long the filter is, in frames of the lower rate.
const LENGTH: f64 = 128.0;
/// Kaiser window: what does not fit into the new rate is down by 80 dB.
const KAISER_BETA: f64 = 8.0;
/// From where on the highs are filtered out, of the lower rate: 20.1 kHz at
/// 44.1. The middle of the slope, which ends at half the rate.
const CORNER: f64 = 0.48;

/// `x` at another rate. The start stays where it was: the filter delays by
/// about 0.1 ms or less, and nothing comes out before what caused it.
pub(crate) fn resample(x: &[f32], from: SampleRate, to: SampleRate) -> Vec<f32> {
    if from == to {
        return x.to_vec();
    }
    let (from, to) = (from.as_hz() as usize, to.as_hz() as usize);
    let shared = gcd(from, to);
    // The filter is worked out at `up` times the old rate, which is `down`
    // times the new one.
    let (up, down) = (to / shared, from / shared);
    let filter = filter(from, to, up);

    let frames = (x.len() * up + filter.len()).div_ceil(down);
    (0..frames)
        .map(|n| {
            let at = n * down;
            let newest = (at / up).min(x.len().saturating_sub(1));
            let mut sum = 0.0;
            for i in (0..=newest).rev() {
                let Some(weight) = filter.get(at - i * up) else {
                    break;
                };
                sum += f64::from(x[i]) * weight;
            }
            sum as f32
        })
        .collect()
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

fn filter(from: usize, to: usize, up: usize) -> Vec<f64> {
    let lower = from.min(to) as f64;
    // Frames of the high rate per frame of the lower one.
    let step = (from * up) as f64 / lower;
    let len = (LENGTH * step).round() as usize;
    let middle = (len - 1) as f64 / 2.0;
    let even: Vec<f64> = (0..len)
        .map(|i| {
            let d = i as f64 - middle;
            let window = bessel_i0(KAISER_BETA * (1.0 - (d / middle).powi(2)).max(0.0).sqrt());
            let angle = 2.0 * PI * CORNER * d / step;
            window * if d == 0.0 { 1.0 } else { angle.sin() / angle }
        })
        .collect();
    let mut early = soonest(&even);
    // The frames are as far apart as they are, so a response at another rate
    // needs another height to have the same effect.
    let sum: f64 = early.iter().sum();
    let height = up as f64 * from as f64 / to as f64 / sum;
    early.iter_mut().for_each(|x| *x *= height);
    early
}

/// The filter that treats every frequency's level the same and is over with it
/// as soon as possible ("minimum phase"), by way of the cepstrum.
fn soonest(filter: &[f64]) -> Vec<f64> {
    let size = (8 * filter.len()).next_power_of_two();
    let fft = Fft::new(size);
    let mut data: Vec<Complex> = vec![[0.0; 2]; size];
    for (data, x) in data.iter_mut().zip(filter) {
        data[0] = *x;
    }
    fft.forward(&mut data);
    let most = data.iter().fold(0.0_f64, |p, [a, b]| p.max(a.hypot(*b)));
    for x in &mut data {
        // Even and real, so that forward and back are the same.
        *x = [(x[0].hypot(x[1]) / most).max(1.0e-6).ln(), 0.0];
    }
    fft.forward(&mut data);
    for (i, x) in data.iter_mut().enumerate() {
        let times = match i {
            0 => 1.0,
            _ if i == size / 2 => 1.0,
            _ if i < size / 2 => 2.0,
            _ => 0.0,
        };
        *x = [times * x[0] / size as f64, 0.0];
    }
    fft.forward(&mut data);
    for x in &mut data {
        let height = x[0].exp();
        // Its mirror image, so that going forward is going back.
        *x = [height * x[1].cos(), -height * x[1].sin()];
    }
    fft.forward(&mut data);
    data[..filter.len()].iter().map(|x| x[0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(x: &[f32], hz: f64, rate: SampleRate) -> f64 {
        let mut sums = [0.0; 2];
        for (i, &x) in x.iter().enumerate() {
            let (sin, cos) = (2.0 * PI * hz * i as f64 / rate.as_f64()).sin_cos();
            sums[0] += f64::from(x) * cos;
            sums[1] += f64::from(x) * sin;
        }
        20.0 * sums[0].hypot(sums[1]).log10()
    }

    #[test]
    fn the_response_stays_and_nothing_comes_early() {
        for from in SampleRate::ALL {
            for to in SampleRate::ALL {
                // A click that starts at once is the hardest.
                let mut x = vec![0.0_f32; 300];
                x[0] = 1.0;
                x[211] = 0.25;
                let y = resample(&x, from, to);
                let mut worst = 0.0_f64;
                for hz in [0.0, 50.0, 1000.0, 5000.0, 12_000.0, 18_000.0] {
                    worst = worst.max((response(&y, hz, to) - response(&x, hz, from)).abs());
                }
                let peak = (0..y.len()).max_by(|&a, &b| y[a].abs().total_cmp(&y[b].abs()));
                let late = 1000.0 * peak.unwrap() as f64 / to.as_f64();
                println!("{from:?} to {to:?}: within {worst:.4} dB, peak at {late:.3} ms");
                assert!(worst < 0.02, "{from:?} to {to:?}: {worst}");
                assert!(late < 0.15, "{from:?} to {to:?}: {late} ms");
            }
        }
    }

    #[test]
    fn what_does_not_fit_is_filtered_out() {
        let (from, to) = (SampleRate::Hz96000, SampleRate::Hz44100);
        let x: Vec<f32> = (0..9600)
            .map(|i| (2.0 * PI * 30_000.0 * f64::from(i) / 96_000.0).sin() as f32)
            .collect();
        let y = resample(&x, from, to);
        let peak = y[300..4000].iter().fold(0.0_f32, |p, x| p.max(x.abs()));
        assert!(peak < 1.0e-3, "{peak}");
    }
}
